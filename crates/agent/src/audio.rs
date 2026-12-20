//! Voice input helpers: fixed-size chunking and a simple energy gate.
//!
//! Pure, so the microphone backend (cpal, in the platform layer) is the only
//! untestable part. Samples are 16-bit PCM as the wire format uses.

/// Splits a PCM stream into fixed-size chunks, buffering the remainder.
#[derive(Debug)]
pub struct Chunker {
    size: usize,
    pending: Vec<i16>,
}

impl Chunker {
    pub fn new(size: usize) -> Self {
        Self { size: size.max(1), pending: Vec::new() }
    }

    /// Add samples, returning every complete chunk produced.
    pub fn push(&mut self, samples: &[i16]) -> Vec<Vec<i16>> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= self.size {
            let rest = self.pending.split_off(self.size);
            out.push(std::mem::replace(&mut self.pending, rest));
        }
        out
    }

    /// The partial chunk at the end of a stream, if any.
    pub fn flush(&mut self) -> Option<Vec<i16>> {
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }
}

/// Root-mean-square level; 0 for silence.
pub fn rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / samples.len() as f64).sqrt()
}

/// Energy gate: is this chunk loud enough to be speech?
pub fn is_speech(samples: &[i16], threshold: f64) -> bool {
    rms(samples) >= threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunker_carries_the_remainder() {
        let mut chunker = Chunker::new(4);
        assert!(chunker.push(&[1, 2, 3]).is_empty());
        let chunks = chunker.push(&[4, 5, 6]);
        assert_eq!(chunks, vec![vec![1, 2, 3, 4]]);
        assert_eq!(chunker.flush(), Some(vec![5, 6]));
        assert_eq!(chunker.flush(), None);
    }

    #[test]
    fn chunker_splits_many_at_once() {
        let mut chunker = Chunker::new(2);
        assert_eq!(chunker.push(&[1, 2, 3, 4, 5]), vec![vec![1, 2], vec![3, 4]]);
        assert_eq!(chunker.flush(), Some(vec![5]));
    }

    #[test]
    fn rms_measures_level() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0, 0, 0]), 0.0);
        assert!((rms(&[100, -100]) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn speech_gate_is_a_threshold() {
        let quiet = [10i16, -10];
        let loud = [1000i16, -1000];
        assert!(!is_speech(&quiet, 100.0));
        assert!(is_speech(&loud, 100.0));
    }
}
