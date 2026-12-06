use std::fmt::{Display, Formatter};
use std::sync::Arc;

use bytes::Bytes;
use ffmpeg_next::Rational;

use crate::output::OutputMessage;
use crate::packet::RawPacket;

pub type RawFrameSender = tokio::sync::broadcast::Sender<RawFrameCmd>;
pub type RawFrameReceiver = tokio::sync::broadcast::Receiver<RawFrameCmd>;

#[derive(Clone)]
pub enum RawFrameCmd {
    Data(RawFrame),
    EOF,
}

#[derive(Clone)]
pub enum RawFrame {
    Video(RawVideoFrame),
    Audio(RawAudioFrame),
}

#[derive(Clone)]
pub struct RawAudioFrame {
    frame: Arc<ffmpeg_next::frame::Audio>,
}

impl RawAudioFrame {
    pub fn pts(&self) -> Option<i64> {
        self.frame.pts()
    }

    pub fn timestamp(&self) -> Option<i64> {
        self.frame.timestamp()
    }

    pub fn format(&self) -> ffmpeg_next::format::Sample {
        self.frame.format()
    }

    pub fn get_mut(&mut self) -> &mut ffmpeg_next::frame::Audio {
        Arc::make_mut(&mut self.frame)
    }

    pub fn as_audio(&self) -> &ffmpeg_next::frame::Audio {
        &self.frame
    }
}

impl From<ffmpeg_next::frame::Audio> for RawAudioFrame {
    fn from(frame: ffmpeg_next::frame::Audio) -> Self {
        Self {
            frame: Arc::new(frame),
        }
    }
}

#[derive(Clone)]
pub struct RawVideoFrame {
    frame: Arc<ffmpeg_next::frame::Video>,
    /// The capture buffer holding these pixels, exported as a DMABUF, so a
    /// hardware encoder can read it directly. Cleared once pixels are copied.
    #[cfg(feature = "rockchip")]
    dmabuf: Option<crate::v4l2_dmabuf::DmabufRef>,
}

impl From<ffmpeg_next::frame::Video> for RawVideoFrame {
    fn from(frame: ffmpeg_next::frame::Video) -> Self {
        Self {
            frame: Arc::new(frame),
            #[cfg(feature = "rockchip")]
            dmabuf: None,
        }
    }
}

/// Converts a raw video packet into a RawFrame::Video. Used when input is already raw (e.g. RAWVIDEO)
/// and needs to be fed to the encoder as frame. Requires stream dimensions and pixel format.
/// The frame references the packet's (ref-counted) buffer instead of copying a
/// whole picture per frame; pixel writes go through [`RawVideoFrame::get_mut`],
/// which copies first while the buffer is still shared.
pub fn packet_to_raw_video_frame(
    packet: RawPacket,
    width: u32,
    height: u32,
    pixel_format: ffmpeg_next::format::Pixel,
) -> anyhow::Result<RawFrame> {
    use ffmpeg_next::frame::Video;
    if width == 0 || height == 0 {
        anyhow::bail!("invalid video size {}x{}", width, height);
    }
    if pixel_format == ffmpeg_next::format::Pixel::None {
        anyhow::bail!("invalid pixel format for raw video");
    }
    let width_i = i32::try_from(width)?;
    let height_i = i32::try_from(height)?;
    // SAFETY: this call only computes the size for validated integer dimensions.
    let required = unsafe {
        ffmpeg_next::ffi::av_image_get_buffer_size(pixel_format.into(), width_i, height_i, 1)
    };
    anyhow::ensure!(required > 0, "invalid raw video image layout");
    let packet_data = packet.packet().data().unwrap_or_default();
    anyhow::ensure!(
        packet_data.len() >= usize::try_from(required)?,
        "truncated raw video packet"
    );
    let buffer = {
        use ffmpeg_next::codec::packet::Ref;
        // SAFETY: reading the buffer field of a live packet.
        unsafe { (*packet.packet().as_ptr()).buf }
    };
    anyhow::ensure!(!buffer.is_null(), "raw video packet is not ref-counted");
    let mut frame = Video::empty();
    // SAFETY: `frame` is a fresh, exclusively owned AVFrame. buf[0] takes its
    // own reference to the packet's buffer, which keeps `packet_data` (inside
    // that buffer) alive for the frame's lifetime; av_frame_free drops it.
    // fill_arrays only computes plane pointers/strides into the tightly packed
    // image, whose full size was checked above.
    unsafe {
        let destination = &mut *frame.as_mut_ptr();
        destination.buf[0] = ffmpeg_next::ffi::av_buffer_ref(buffer);
        anyhow::ensure!(!destination.buf[0].is_null(), "out of memory");
        destination.format = ffmpeg_next::ffi::AVPixelFormat::from(pixel_format) as i32;
        destination.width = width_i;
        destination.height = height_i;
        let ret = ffmpeg_next::ffi::av_image_fill_arrays(
            destination.data.as_mut_ptr(),
            destination.linesize.as_mut_ptr(),
            packet_data.as_ptr(),
            pixel_format.into(),
            width_i,
            height_i,
            1,
        );
        anyhow::ensure!(ret >= 0, "invalid raw video plane layout");
    }
    frame.set_pts(packet.pts());
    #[allow(unused_mut)]
    let mut frame = RawVideoFrame::from(frame);
    #[cfg(feature = "rockchip")]
    {
        frame.dmabuf = packet.dmabuf().cloned();
    }
    Ok(RawFrame::Video(frame))
}

impl RawVideoFrame {
    pub fn width(&self) -> u32 {
        self.frame.width()
    }

    pub fn height(&self) -> u32 {
        self.frame.height()
    }

    pub fn format(&self) -> ffmpeg_next::format::Pixel {
        self.frame.format()
    }

    pub fn pts(&self) -> Option<i64> {
        self.frame.pts()
    }

    pub fn get_mut(&mut self) -> &mut ffmpeg_next::frame::Video {
        // Pixels may be rewritten (after a copy): they no longer match the
        // capture buffer.
        #[cfg(feature = "rockchip")]
        {
            self.dmabuf = None;
        }
        let frame = Arc::make_mut(&mut self.frame);
        // SAFETY: `frame` owns a live AVFrame. This only checks whether its
        // FFmpeg buffers (possibly shared by a property copy) are exclusive.
        if unsafe { ffmpeg_next::ffi::av_frame_is_writable(frame.as_mut_ptr()) } == 0 {
            *frame = frame.clone();
        }
        frame
    }

    #[cfg(feature = "rockchip")]
    pub fn dmabuf(&self) -> Option<&crate::v4l2_dmabuf::DmabufRef> {
        self.dmabuf.as_ref()
    }

    /// Change PTS without exposing mutable access to shared pixel buffers.
    pub fn set_pts(&mut self, pts: Option<i64>) {
        self.props_mut().set_pts(pts);
    }

    /// Mutable access for frame *properties* (pts, picture type, ...) only.
    /// When the frame is shared (a decoded frame fanned out to several
    /// subscribers), this makes a new `AVFrame` referencing the same
    /// ref-counted pixel buffers instead of copying them like [`Self::get_mut`].
    /// Never write pixel data through it: the buffers are still shared.
    fn props_mut(&mut self) -> &mut ffmpeg_next::frame::Video {
        if Arc::get_mut(&mut self.frame).is_none() {
            let mut shallow = ffmpeg_next::frame::Video::empty();
            // SAFETY: both pointers are valid AVFrames owned by live wrappers;
            // av_frame_ref only adds references to the source's buffers and
            // copies its properties into the empty destination.
            let ret = unsafe {
                ffmpeg_next::ffi::av_frame_ref(shallow.as_mut_ptr(), self.frame.as_ptr())
            };
            if ret < 0 {
                // Not ref-counted (cannot share buffers): fall back to a copy.
                return Arc::make_mut(&mut self.frame);
            }
            self.frame = Arc::new(shallow);
        }
        // Unique now, so make_mut hands out the frame without copying.
        Arc::make_mut(&mut self.frame)
    }

    pub fn data(&self) -> Bytes {
        Bytes::copy_from_slice(self.frame.data(0))
    }

    /// Every plane, tightly packed (no row padding), in the layout
    /// `av_image_get_buffer_size(format, width, height, 1)` describes: e.g.
    /// yuv420p is the full Y plane, then U, then V. [`Self::data`] only has
    /// plane 0, with its stride padding.
    pub fn packed_data(&self) -> anyhow::Result<Bytes> {
        let f = &*self.frame;
        let fmt: ffmpeg_next::ffi::AVPixelFormat = f.format().into();
        let (w, h) = (f.width() as i32, f.height() as i32);
        // SAFETY: plain size computation from format and dimensions.
        let size = unsafe { ffmpeg_next::ffi::av_image_get_buffer_size(fmt, w, h, 1) };
        if size < 0 {
            anyhow::bail!("cannot pack {:?} {}x{} frame", f.format(), w, h);
        }
        let mut out = vec![0u8; size as usize];
        // SAFETY: `out` holds exactly `size` bytes for this format/geometry,
        // and the source data/linesize arrays come from a valid, allocated
        // frame of that format and geometry.
        let ret = unsafe {
            let src = f.as_ptr();
            ffmpeg_next::ffi::av_image_copy_to_buffer(
                out.as_mut_ptr(),
                size,
                (*src).data.as_ptr() as *const *const u8,
                (*src).linesize.as_ptr(),
                fmt,
                w,
                h,
                1,
            )
        };
        if ret < 0 {
            anyhow::bail!("av_image_copy_to_buffer failed: {ret}");
        }
        Ok(Bytes::from(out))
    }

    /// Borrow the inner decoded frame (all planes) — needed to feed a scaler.
    /// `data()` only exposes plane 0.
    pub fn as_video(&self) -> &ffmpeg_next::frame::Video {
        &self.frame
    }

    pub fn is_key(&self) -> bool {
        self.frame.is_key()
    }

    pub fn pts_ms(&self, time_base: Rational) -> Option<u64> {
        let num = u64::try_from(time_base.numerator()).ok()?;
        let den = u64::try_from(time_base.denominator())
            .ok()
            .filter(|&d| d > 0)?;
        self.frame.pts().map(|pts| {
            let pts_u = u128::from(pts.max(0) as u64);
            let ms = pts_u * u128::from(num) * 1000 / u128::from(den);
            u64::try_from(ms).unwrap_or(u64::MAX)
        })
    }
}

#[derive(Debug, Default)]
pub struct VideoFrame {
    pub data: Bytes,
    pub width: u32,
    pub height: u32,
    // AVPixelFormat
    pub format: i32,
    pub pts: i64,
    pub dts: i64,
    pub is_key: bool,
    // AVCodecID
    pub codec_id: i32,
}

impl VideoFrame {
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserve the public frame constructor and its independent media fields"
    )]
    pub fn new(
        data: Vec<u8>,
        width: u32,
        height: u32,
        format: i32,
        pts: i64,
        dts: i64,
        is_key: bool,
        codec_id: i32,
    ) -> Self {
        Self {
            data: Bytes::from(data),
            width,
            height,
            format,
            pts,
            dts,
            is_key,
            codec_id,
        }
    }

    pub fn new_encoded(data: Vec<u8>, width: u32, height: u32, codec_id: i32) -> Self {
        Self {
            data: Bytes::from(data),
            width,
            height,
            codec_id,
            ..Default::default()
        }
    }

    pub fn pts_ms(&self, time_base: Rational) -> f64 {
        let pts_u = self.pts.max(0) as f64;
        let num = time_base.numerator() as f64;
        let den = time_base.denominator() as f64;
        pts_u * num * 1000.0 / den
    }

    pub fn dts_ms(&self, time_base: Rational) -> f64 {
        let dts_u = self.dts.max(0) as f64;
        let num = time_base.numerator() as f64;
        let den = time_base.denominator() as f64;
        dts_u * num * 1000.0 / den
    }
}

impl Display for VideoFrame {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), std::fmt::Error> {
        write!(
            f,
            "VideoFrame data_len: {}, width: {}, height: {}, format: {}, pts: {}, dts: {}, is_key: {}, codec_id: {}",
            self.data.len(),
            self.width,
            self.height,
            self.format,
            self.pts,
            self.dts,
            self.is_key,
            self.codec_id
        )
    }
}

impl Clone for VideoFrame {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            width: self.width,
            height: self.height,
            format: self.format,
            pts: self.pts,
            dts: self.dts,
            is_key: self.is_key,
            codec_id: self.codec_id,
        }
    }
}

impl TryFrom<RawFrame> for VideoFrame {
    type Error = anyhow::Error;
    fn try_from(value: RawFrame) -> Result<Self, Self::Error> {
        if let RawFrame::Video(frame) = value {
            Ok(Self {
                data: frame.packed_data()?,
                width: frame.width(),
                height: frame.height(),
                format: frame.format() as i32,
                pts: frame.pts().unwrap_or(0),
                dts: 0,
                is_key: frame.is_key(),
                codec_id: ffmpeg_next::codec::Id::None as i32,
            })
        } else {
            Err(anyhow::anyhow!("not a video frame"))
        }
    }
}

impl From<OutputMessage> for VideoFrame {
    fn from(value: OutputMessage) -> Self {
        Self {
            data: value.data,
            width: value.width,
            height: value.height,
            format: 0,
            pts: value.pts.unwrap_or(0),
            dts: value.dts.unwrap_or(0),
            is_key: value.is_key,
            codec_id: value.codec_id,
        }
    }
}

impl From<RawPacket> for VideoFrame {
    fn from(packet: RawPacket) -> Self {
        Self {
            data: packet.data(),
            width: 0,
            height: 0,
            format: 0,
            pts: packet.pts().unwrap_or(0),
            dts: packet.dts().unwrap_or(0),
            is_key: packet.is_key(),
            codec_id: 0,
        }
    }
}

#[cfg(test)]
#[path = "frame_test.rs"]
mod frame_test;
