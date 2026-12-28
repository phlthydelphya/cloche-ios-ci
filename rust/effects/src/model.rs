//! The person mask's model (`model/README.md`), run with tract.

use tract_onnx::prelude::*;

use crate::people::{MASK_H, MASK_W};

static MODEL: &[u8] = include_bytes!("../model/selfie_segmenter_landscape.onnx");

pub struct Segmenter {
    plan: std::sync::Arc<TypedRunnableModel>,
}

impl Segmenter {
    pub fn load() -> TractResult<Self> {
        let plan = tract_onnx::onnx()
            .model_for_read(&mut std::io::Cursor::new(MODEL))?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self { plan })
    }

    /// The chance each pixel is the person, 0 to 1, from the model's picture: `MASK_W` ×
    /// `MASK_H` RGB bytes.
    pub fn run(&self, rgb: &[u8]) -> TractResult<Vec<f32>> {
        if rgb.len() < MASK_W * MASK_H * 3 {
            return Err(TractError::msg("short picture"));
        }
        let input: Tensor =
            tract_ndarray::Array4::<f32>::from_shape_fn((1, 3, MASK_H, MASK_W), |(_, c, y, x)| {
                f32::from(rgb[(y * MASK_W + x) * 3 + c]) / 255.0
            })
            .into();
        let out = self.plan.run(tvec!(input.into()))?;
        let view = out[0].try_as_plain_ram()?;
        Ok(view.as_slice::<f32>()?.to_vec())
    }
}
