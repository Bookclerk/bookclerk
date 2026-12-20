//! Build per-sample offset / timing tables from stbl boxes.

use crate::error::{Mp4Error, Result};

/// One run from the sample-to-chunk (`stsc`) table.
#[derive(Debug, Clone)]
pub struct ChunkMapEntry {
    /// 1-based first chunk index for this `stsc` entry.
    pub first_chunk: u32,
    /// Number of samples in each chunk of this run.
    pub samples_per_chunk: u32,
    /// 1-based index into the sample description table.
    pub sample_description_index: u32,
}

/// One audio sample, located and timed.
#[derive(Debug, Clone)]
pub struct SampleInfo {
    /// Absolute file offset of the sample payload.
    pub offset: u64,
    /// Total box size in bytes including the header.
    pub size: u32,
    /// Composition start time in media timescale ticks.
    pub start_cts: u64,
    /// Sample duration in media timescale ticks.
    pub duration: u32,
    /// 1-based chunk index that contains this sample.
    pub chunk_index: u32,
    /// 1-based index into the track's sample description table (`stsd`)
    /// naming the decoder configuration this sample uses.
    pub description_index: u32,
}

/// Builds a flat sample table from `stts` / `stsc` / `stsz` / `stco` (or `co64`).
///
/// # Arguments
///
/// * `stts` - Numeric `stts` value for this call.
/// * `stsc` - `stsc` input for this call.
/// * `sample_sizes` - Numeric `sample_sizes` value for this call.
/// * `chunk_offsets` - Numeric `chunk_offsets` value for this call.
///
/// # Returns
///
/// On success, the inner `Vec<SampleInfo>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn build_samples(
    stts: &[(u32, u32)],
    stsc: &[ChunkMapEntry],
    sample_sizes: &[u32],
    chunk_offsets: &[u64],
) -> Result<Vec<SampleInfo>> {
    if stsc.is_empty() {
        return Err(Mp4Error::container("stsc is empty"));
    }
    if chunk_offsets.is_empty() {
        return Err(Mp4Error::container("no chunk offsets"));
    }

    // `stts` counts come from the file, so stop expanding once every sample has a
    // duration: extra entries would be truncated below anyway, and a forged
    // count of `u32::MAX` must not allocate gigabytes first. One spare entry
    // keeps the empty-`stsz` case on its original path.
    let duration_cap = sample_sizes.len().max(1);
    let mut durations = Vec::with_capacity(sample_sizes.len());
    'stts: for &(count, delta) in stts {
        for _ in 0..count {
            if durations.len() == duration_cap {
                break 'stts;
            }
            durations.push(delta);
        }
    }
    if durations.len() != sample_sizes.len() {
        // Some files use a single stts entry covering all samples; if stts is short,
        // pad with the last delta. If longer, truncate.
        if durations.is_empty() {
            return Err(Mp4Error::container("stts produced no sample durations"));
        }
        if durations.len() < sample_sizes.len() {
            let last = *durations.last().unwrap();
            durations.resize(sample_sizes.len(), last);
        } else {
            durations.truncate(sample_sizes.len());
        }
    }

    // Expand stsc → (samples per chunk, description) for each chunk in one
    // forward pass. A chunk takes the last run of the leading runs whose
    // first chunk is at or before it; that prefix only grows as the chunk
    // number does, so one cursor serves every chunk and a table of one run
    // per chunk stays linear rather than quadratic.
    let mut chunk_runs = Vec::with_capacity(chunk_offsets.len());
    // `leading` counts the runs before the first one that starts after the
    // chunk; the chunk takes the last of them (the first run when none).
    let mut leading = 0usize;
    for chunk_idx in 0..chunk_offsets.len() {
        let chunk_number = u32::try_from(chunk_idx + 1)
            .map_err(|_| Mp4Error::container("chunk count exceeds 32 bits"))?;
        while stsc
            .get(leading)
            .is_some_and(|run| run.first_chunk <= chunk_number)
        {
            leading += 1;
        }
        let entry = &stsc[leading.saturating_sub(1)];
        chunk_runs.push((entry.samples_per_chunk, entry.sample_description_index));
    }

    let total_from_chunks: u64 = chunk_runs.iter().map(|(n, _)| u64::from(*n)).sum();
    if total_from_chunks != sample_sizes.len() as u64 {
        return Err(Mp4Error::container(format!(
            "sample count mismatch: stsz={} vs stsc/chunks={total_from_chunks}",
            sample_sizes.len()
        )));
    }

    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut sample_idx = 0usize;
    let mut cts = 0u64;
    for (chunk_idx, &chunk_offset) in chunk_offsets.iter().enumerate() {
        let mut offset = chunk_offset;
        let (spc, description_index) = chunk_runs[chunk_idx];
        for _ in 0..spc {
            let size = sample_sizes[sample_idx];
            let duration = durations[sample_idx];
            samples.push(SampleInfo {
                offset,
                size,
                start_cts: cts,
                duration,
                chunk_index: chunk_idx as u32,
                description_index,
            });
            offset = offset
                .checked_add(u64::from(size))
                .ok_or_else(|| Mp4Error::container("sample offset overflows u64"))?;
            cts = cts.saturating_add(u64::from(duration));
            sample_idx += 1;
        }
    }
    Ok(samples)
}

/// Indices of the samples whose media time overlaps `[start_ms, end_ms)`.
///
/// Indices rather than clones: a long audiobook has millions of samples, and the
/// caller needs the original positions anyway to line up any per-sample state it
/// keeps of its own. Output composition times are rebased by the writer.
///
/// # Arguments
///
/// * `samples` - `samples` input for this call.
/// * `timescale` - Numeric `timescale` value for this call.
/// * `start_ms` - Numeric `start_ms` value for this call.
/// * `end_ms` - Numeric `end_ms` value for this call.
///
/// # Returns
///
/// Collected results (may be empty).
#[must_use]
pub fn select_samples_by_ms(
    samples: &[SampleInfo],
    timescale: u32,
    start_ms: u64,
    end_ms: Option<u64>,
) -> Vec<usize> {
    if timescale == 0 {
        return (0..samples.len()).collect();
    }
    let start_ticks = start_ms.saturating_mul(u64::from(timescale)) / 1000;
    let end_ticks = end_ms.map(|ms| ms.saturating_mul(u64::from(timescale)) / 1000);

    let mut kept = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        let sample_end = sample.start_cts.saturating_add(u64::from(sample.duration));
        if sample_end <= start_ticks {
            continue;
        }
        if let Some(end) = end_ticks {
            if sample.start_cts >= end {
                break;
            }
        }
        kept.push(index);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_linear_samples() {
        let stts = vec![(4, 1024)];
        let stsc = vec![ChunkMapEntry {
            first_chunk: 1,
            samples_per_chunk: 2,
            sample_description_index: 1,
        }];
        let sizes = vec![100, 110, 120, 130];
        let offsets = vec![1000, 2000];
        let samples = build_samples(&stts, &stsc, &sizes, &offsets).unwrap();
        assert_eq!(samples.len(), 4);
        assert_eq!(samples[0].offset, 1000);
        assert_eq!(samples[1].offset, 1100);
        assert_eq!(samples[2].offset, 2000);
        assert_eq!(samples[3].start_cts, 3 * 1024);
    }

    #[test]
    fn a_chunk_running_past_u64_max_is_refused() {
        let stts = vec![(2, 1024)];
        let stsc = vec![ChunkMapEntry {
            first_chunk: 1,
            samples_per_chunk: 2,
            sample_description_index: 1,
        }];
        let err = build_samples(&stts, &stsc, &[100, 110], &[u64::MAX]).unwrap_err();
        assert!(err.to_string().contains("overflows"), "{err}");
    }

    #[test]
    fn forged_stts_count_does_not_expand_past_sample_count() {
        // A `u32::MAX` count used to push four billion durations before the
        // length check truncated them (found by the `mp4_parse` fuzz target).
        let stts = vec![(u32::MAX, 1024)];
        let stsc = vec![ChunkMapEntry {
            first_chunk: 1,
            samples_per_chunk: 2,
            sample_description_index: 1,
        }];
        let samples = build_samples(&stts, &stsc, &[100, 110], &[1000]).unwrap();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1].start_cts, 1024);
    }

    #[test]
    fn each_chunk_takes_its_run_and_description() {
        let stsc = [
            ChunkMapEntry {
                first_chunk: 1,
                samples_per_chunk: 2,
                sample_description_index: 1,
            },
            ChunkMapEntry {
                first_chunk: 3,
                samples_per_chunk: 1,
                sample_description_index: 2,
            },
        ];
        let samples = build_samples(&[(5, 1024)], &stsc, &[10; 5], &[100, 200, 300]).unwrap();
        let per_chunk: Vec<_> = samples
            .iter()
            .map(|s| (s.chunk_index, s.description_index))
            .collect();
        assert_eq!(per_chunk, [(0, 1), (0, 1), (1, 1), (1, 1), (2, 2)]);
    }

    #[test]
    fn runs_out_of_order_map_as_a_restarting_scan_would() {
        // A scan from the first run stops at the first run that starts after
        // the chunk, so chunks 1 and 2 take the first run (3 samples each)
        // even though the second names chunk 1.
        let stsc = [
            ChunkMapEntry {
                first_chunk: 3,
                samples_per_chunk: 3,
                sample_description_index: 1,
            },
            ChunkMapEntry {
                first_chunk: 1,
                samples_per_chunk: 1,
                sample_description_index: 2,
            },
        ];
        let samples = build_samples(&[(7, 1)], &stsc, &[1; 7], &[0, 10, 20]).unwrap();
        let per_chunk: Vec<_> = samples
            .iter()
            .map(|s| (s.chunk_index, s.description_index))
            .collect();
        assert_eq!(
            per_chunk,
            [(0, 1), (0, 1), (0, 1), (1, 1), (1, 1), (1, 1), (2, 2)]
        );
    }

    #[test]
    fn one_run_per_chunk_maps_every_chunk_in_order() {
        // 200k chunks, one run each: a restart from the first run per chunk
        // would make tens of billions of comparisons.
        let chunks = 200_000u32;
        let stsc: Vec<_> = (1..=chunks)
            .map(|first_chunk| ChunkMapEntry {
                first_chunk,
                samples_per_chunk: 1,
                sample_description_index: 1 + first_chunk % 2,
            })
            .collect();
        let offsets: Vec<u64> = (0..u64::from(chunks)).map(|i| i * 10).collect();
        let sizes = vec![10; chunks as usize];
        let samples = build_samples(&[(chunks, 1)], &stsc, &sizes, &offsets).unwrap();
        assert_eq!(samples.len(), chunks as usize);
        assert_eq!(samples[1].description_index, 1);
        assert_eq!(samples[2].description_index, 2);
    }

    #[test]
    fn selects_by_time() {
        let samples: Vec<_> = (0..10)
            .map(|i| SampleInfo {
                offset: i * 100,
                size: 50,
                start_cts: i * 1000,
                duration: 1000,
                chunk_index: 0,
                description_index: 1,
            })
            .collect();
        // timescale 1000 → 1 tick = 1 ms. Keep 2000..5000 ms.
        assert_eq!(
            select_samples_by_ms(&samples, 1000, 2000, Some(5000)),
            vec![2, 3, 4]
        );
        // An open end runs to the last sample.
        assert_eq!(select_samples_by_ms(&samples, 1000, 8000, None), vec![8, 9]);
        // A timescale of zero cannot be converted, so nothing is dropped.
        assert_eq!(
            select_samples_by_ms(&samples, 0, 2000, Some(5000)).len(),
            10
        );
    }
}
