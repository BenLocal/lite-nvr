(module
  (func (export "rms2") (param f32 f32) (result f32)
    local.get 0 local.get 0 f32.mul
    local.get 1 local.get 1 f32.mul
    f32.add f32.const 0.5 f32.mul f32.sqrt))
