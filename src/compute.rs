use anyhow::{bail, Result};
use std::thread;

pub const MAX_LOCAL_MATRIX_SIZE: usize = 512;
pub const MAX_REMOTE_MATRIX_SIZE: usize = 128;

pub fn validate_matrix(n: usize, a: &[f32], b: &[f32], max_size: usize) -> Result<()> {
    if n == 0 || n > max_size {
        bail!("matrix dimension must be between 1 and {max_size}");
    }
    let elements = n.checked_mul(n).ok_or_else(|| anyhow::anyhow!("matrix size overflow"))?;
    if a.len() != elements || b.len() != elements {
        bail!("matrix buffers must each contain exactly n*n elements");
    }
    if a.iter().chain(b.iter()).any(|value| !value.is_finite()) {
        bail!("matrix values must be finite");
    }
    Ok(())
}

pub fn matmul_cpu(n: usize, a: &[f32], b: &[f32], workers: usize) -> Result<Vec<f32>> {
    validate_matrix(n, a, b, MAX_LOCAL_MATRIX_SIZE)?;
    let workers = workers.max(1).min(n).min(8);
    let rows_per_worker = (n + workers - 1) / workers;
    let mut output = vec![0.0_f32; n * n];

    thread::scope(|scope| {
        let mut first_row = 0usize;
        for output_chunk in output.chunks_mut(rows_per_worker * n) {
            let chunk_first_row = first_row;
            first_row += output_chunk.len() / n;
            scope.spawn(move || {
                for (local_row, row_output) in output_chunk.chunks_mut(n).enumerate() {
                    let row = chunk_first_row + local_row;
                    for column in 0..n {
                        let mut sum = 0.0_f32;
                        for k in 0..n {
                            sum = a[row * n + k].mul_add(b[k * n + column], sum);
                        }
                        row_output[column] = sum;
                    }
                }
            });
        }
    });

    Ok(output)
}

pub fn demo_matrix(n: usize, salt: u32) -> Vec<f32> {
    (0..n * n)
        .map(|index| (((index as u32).wrapping_mul(17).wrapping_add(salt)) % 101) as f32 / 101.0)
        .collect()
}

pub fn checksum(values: &[f32]) -> f64 {
    values.iter().map(|value| f64::from(*value)).sum()
}

#[cfg(test)]
mod tests {
    use super::{matmul_cpu, validate_matrix};

    #[test]
    fn multiplies_two_by_two_matrices() {
        let result = matmul_cpu(
            2,
            &[1.0, 2.0, 3.0, 4.0],
            &[5.0, 6.0, 7.0, 8.0],
            2,
        ).unwrap();
        assert_eq!(result, vec![19.0, 22.0, 43.0, 50.0]);
    }

    #[test]
    fn rejects_wrong_buffer_length() {
        assert!(validate_matrix(2, &[1.0], &[1.0; 4], 8).is_err());
    }

    #[test]
    fn rejects_non_finite_values() {
        assert!(validate_matrix(1, &[f32::NAN], &[1.0], 8).is_err());
    }
}
