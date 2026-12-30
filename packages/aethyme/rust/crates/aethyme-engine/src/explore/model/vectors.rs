//! Token vectors and their sums.

pub(super) const DIMENSIONS: usize = 128;
/// Two values per byte.
const ROW_BYTES: usize = DIMENSIONS / 2;
static VECTORS: &[u8] = include_bytes!("vectors.bin");

/// A sum of token vectors. Only its direction matters.
pub(super) type Vector = [i32; DIMENSIONS];

pub(super) fn add_token(sum: &mut Vector, token: u32) {
    let start = token as usize * ROW_BYTES;
    let row = &VECTORS[start..start + ROW_BYTES];
    for ([low, high], &byte) in sum.as_chunks_mut::<2>().0.iter_mut().zip(row) {
        *low += i32::from(byte & 15) - 8;
        *high += i32::from(byte >> 4) - 8;
    }
}

/// 1 for the same direction, 0 when either vector is empty.
pub(super) fn cosine(a: &Vector, b: &Vector) -> f64 {
    let dot = |x: &Vector, y: &Vector| {
        let products = x.iter().zip(y).map(|(&x, &y)| i64::from(x) * i64::from(y));
        products.sum::<i64>() as f64
    };
    let lengths = (dot(a, a) * dot(b, b)).sqrt();
    if lengths > 0.0 {
        dot(a, b) / lengths
    } else {
        0.0
    }
}
