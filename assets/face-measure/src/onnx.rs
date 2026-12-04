//! A prepared ONNX network on tract (CPU) with one fixed input shape, and its outputs as plain
//! numbers. Every model in this crate goes through here.

use std::io::Cursor;

use tract_onnx::prelude::*;

use crate::MeasureError;

/// One output of a run: its shape and its numbers, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

pub(crate) struct Network {
    input: Vec<usize>,
    plan: Arc<TypedRunnableModel>,
}

impl Network {
    /// Parses `bytes` and prepares it for exactly `input` (e.g. `[1, 3, 112, 112]`).
    pub(crate) fn load(bytes: &[u8], input: &[usize], what: &str) -> Result<Network, MeasureError> {
        let model = tract_onnx::onnx()
            // Files often state shapes for a different batch or size; derive them from `input`.
            .with_ignore_value_info(true)
            .model_for_read(&mut Cursor::new(bytes))
            .and_then(|model| model.with_input_fact(0, f32::fact(input).into()))
            .and_then(|model| model.into_optimized())
            .and_then(|model| model.into_runnable())
            .map_err(|e| MeasureError::model(what, format!("{e:#}")))?;
        Ok(Network { input: input.to_vec(), plan: model })
    }

    pub(crate) fn input_len(&self) -> usize {
        self.input.iter().product()
    }

    /// Runs one input of exactly `input_len()` numbers.
    pub(crate) fn run(&self, values: Vec<f32>, what: &str) -> Result<Vec<Output>, MeasureError> {
        if values.len() != self.input_len() {
            return Err(MeasureError::input(format!("{what} needs {} input numbers, got {}", self.input_len(), values.len())));
        }
        let tensor = Tensor::from_shape(&self.input, &values).map_err(|e| MeasureError::inference(what, format!("{e:#}")))?;
        let outputs = self.plan.run(tvec!(tensor.into_tvalue())).map_err(|e| MeasureError::inference(what, format!("{e:#}")))?;
        outputs
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let shape = value.shape().to_vec();
                let numbers = value
                    .try_as_plain_ram()
                    .and_then(|view| view.as_slice::<f32>().map(|slice| slice.to_vec()))
                    .map_err(|e| MeasureError::inference(what, format!("output {index}: {e:#}")))?;
                if numbers.iter().any(|v| !v.is_finite()) {
                    return Err(MeasureError::inference(what, format!("output {index} holds numbers that are not finite")));
                }
                Ok(Output { shape, values: numbers })
            })
            .collect()
    }
}
