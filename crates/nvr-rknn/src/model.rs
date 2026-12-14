//! Linux Arm64 RKNN 2.5 ABI (rknn_api.h, toolkit2 2c723177). Worker only.
use anyhow::{Result, ensure};
use libloading::Library;
use std::{
    ffi::{CString, c_void},
    mem::size_of_val,
    path::Path,
    ptr::null_mut,
};

#[repr(C)]
struct Attr {
    index: u32,
    rank: u32,
    dims: [u32; 16],
    name: [u8; 256],
    elements: u32,
    size: u32,
    format: u32,
    dtype: u32,
    quantization: u32,
    fractional: i8,
    zero_point: i32,
    scale: f32,
    width_stride: u32,
    size_with_stride: u32,
    pass_through: u8,
    height_stride: u32,
}

#[repr(C)]
struct Input {
    index: u32,
    data: *mut c_void,
    size: u32,
    pass_through: u8,
    dtype: u32,
    format: u32,
}

#[repr(C)]
struct Output {
    float: u8,
    preallocated: u8,
    index: u32,
    data: *mut c_void,
    size: u32,
}

type Init = unsafe extern "C" fn(*mut u64, *mut c_void, u32, u32, *mut c_void) -> i32;
type Query = unsafe extern "C" fn(u64, u32, *mut c_void, u32) -> i32;
type Set = unsafe extern "C" fn(u64, u32, *mut Input) -> i32;
type Run = unsafe extern "C" fn(u64, *mut c_void) -> i32;
type Get = unsafe extern "C" fn(u64, u32, *mut Output, *mut c_void) -> i32;
type Release = unsafe extern "C" fn(u64, u32, *mut Output) -> i32;
type Destroy = unsafe extern "C" fn(u64) -> i32;

fn check(code: i32, operation: &str) -> Result<()> {
    ensure!(code == 0, "RKNN {operation}: {code}");
    Ok(())
}

pub struct Model {
    lib: Library,
    ctx: u64,
    destroy: Destroy,
    pub width: u32,
    pub height: u32,
    classes: usize,
}

impl Model {
    pub fn load(path: &Path) -> Result<Self> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())?;
        let mut ctx = 0;
        // SAFETY: Load only the host-installed runtime. Function signatures match
        // the 64-bit SDK. The path is NUL-terminated and valid through init.
        let mut model = unsafe {
            let lib = Library::new("librknnrt.so")?;
            let destroy = *lib.get::<Destroy>(b"rknn_destroy")?;
            check(
                lib.get::<Init>(b"rknn_init")?(
                    &mut ctx,
                    path.as_ptr().cast_mut().cast(),
                    0,
                    0,
                    null_mut(),
                ),
                "init",
            )?;
            Self {
                lib,
                ctx,
                destroy,
                width: 0,
                height: 0,
                classes: 0,
            }
        };
        // SAFETY: Query 0 fills two u32 counts. Queries 1 and 2 write an Attr
        // with index zero. Attr contains only numeric fields and permits zero.
        let (input, output) = unsafe {
            let query = model.lib.get::<Query>(b"rknn_query")?;
            let mut counts = [0u32; 2];
            check(
                query(
                    ctx,
                    0,
                    counts.as_mut_ptr().cast(),
                    size_of_val(&counts) as u32,
                ),
                "count",
            )?;
            ensure!(counts == [1, 1], "Expected one input and one output");
            let attr = |kind| -> Result<Attr> {
                let mut a: Attr = std::mem::zeroed();
                check(
                    query(ctx, kind, (&raw mut a).cast(), size_of_val(&a) as u32),
                    "attributes",
                )?;
                Ok(a)
            };
            (attr(1)?, attr(2)?)
        };
        ensure!(
            input.rank == 4 && input.dims[0] == 1,
            "Expected a single RGB image"
        );
        let (w, h) = match input.format {
            0 if input.dims[1] == 3 => (input.dims[3], input.dims[2]),
            1 if input.dims[3] == 3 => (input.dims[2], input.dims[1]),
            _ => anyhow::bail!("Expected NCHW or NHWC with three channels"),
        };
        ensure!(
            (1..=2048).contains(&w) && (1..=2048).contains(&h) && input.elements == w * h * 3,
            "Invalid image dimensions"
        );
        ensure!(
            (2..=65536).contains(&output.elements)
                && output.rank <= 16
                && output.dims[..output.rank as usize]
                    .iter()
                    .filter(|&&n| n > 1)
                    .count()
                    == 1,
            "Expected classification scores"
        );
        model.width = w;
        model.height = h;
        model.classes = output.elements as usize;
        Ok(model)
    }

    pub fn classify(&self, rgb: &mut [u8]) -> Result<super::Prediction> {
        ensure!(
            rgb.len() == (self.width * self.height * 3) as usize,
            "Wrong input size"
        );
        let mut input = Input {
            index: 0,
            data: rgb.as_mut_ptr().cast(),
            size: rgb.len() as u32,
            pass_through: 0,
            dtype: 3,
            format: 1,
        };
        let mut scores = vec![0f32; self.classes];
        let mut output = Output {
            float: 1,
            preallocated: 1,
            index: 0,
            data: scores.as_mut_ptr().cast(),
            size: (scores.len() * 4) as u32,
        };
        // SAFETY: This worker owns the live context and makes synchronous calls
        // only. Both backing slices stay alive through output release.
        unsafe {
            let set = self.lib.get::<Set>(b"rknn_inputs_set")?;
            let run = self.lib.get::<Run>(b"rknn_run")?;
            let get = self.lib.get::<Get>(b"rknn_outputs_get")?;
            let release = self.lib.get::<Release>(b"rknn_outputs_release")?;
            check(set(self.ctx, 1, &mut input), "input")?;
            check(run(self.ctx, null_mut()), "run")?;
            check(get(self.ctx, 1, &mut output, null_mut()), "output")?;
            check(release(self.ctx, 1, &mut output), "release")?;
        }
        ensure!(scores.iter().all(|v| v.is_finite()), "Invalid model scores");
        let (index, &score) = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("nonempty output");
        Ok(super::Prediction {
            index: index as u32,
            score,
        })
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: The context was initialized once and the library is still loaded.
        unsafe {
            (self.destroy)(self.ctx);
        }
    }
}
