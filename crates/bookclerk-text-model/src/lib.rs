//! Runs a text-embedding model pack.
//!
//! The part of an embedding run that does no input or output, so the
//! `embedder` plugin and the search-words Worker (`bookclerk-search-words`,
//! built to Wasm) give the same vector for the same text:
//!
//! 1. [`text`] turns a text into the model's token ids with the whole
//!    vocabulary (`bookclerk-sentencepiece`), and [`text::TextEncoder::resolve`] spells a
//!    token whose row is missing with smaller pieces.
//! 2. The caller fetches each token's table row from the row packs
//!    (`bookclerk-model-pack`), from disk or from a bucket.
//! 3. [`engine`] runs the cut ONNX graph on those rows with `rten`, and
//!    [`unit()`] scales the result to length one.
//!
//! The layout of a model is described in `docs/internals/model-packs.md`.

pub mod engine;
pub mod text;

/// Scales a vector to length one. A vector of zeros stays as it is.
///
/// # Arguments
///
/// * `vector` - What the graph gave.
///
/// # Returns
///
/// The scaled vector, or `None` when a number in it is not finite.
#[must_use]
pub fn unit(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    if vector.iter().any(|number| !number.is_finite()) {
        return None;
    }
    let norm = vector
        .iter()
        .map(|number| f64::from(*number).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm > 0.0 {
        for number in &mut vector {
            // Narrowing back to the vector's own precision.
            #[allow(clippy::cast_possible_truncation)]
            let scaled = (f64::from(*number) / norm) as f32;
            *number = scaled;
        }
    }
    Some(vector)
}

#[cfg(test)]
mod tests {
    use super::unit;

    #[test]
    fn a_vector_is_scaled_to_length_one() {
        assert_eq!(unit(vec![3.0, -4.0]), Some(vec![0.6, -0.8]));
        assert_eq!(unit(vec![0.0, 0.0]), Some(vec![0.0, 0.0]));
        assert_eq!(unit(vec![1.0, f32::NAN]), None);
        assert_eq!(unit(vec![f32::INFINITY]), None);
    }
}
