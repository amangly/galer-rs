use galer_types::{Bar, GalerError, GalerResult, InstrumentId, Timeframe};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Fixed chunk size (256 bars) for copy-on-write structural sharing, inspired by sparse tile stores.
pub const CHUNK_LEN: usize = 256;

/// Copy-on-write chunked OHLCV bar series.
/// Cloning a `BarSeries` is O(chunks) pointer copies, making undo/redo and multi-pane views cheap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarSeries {
    pub instrument: InstrumentId,
    pub timeframe: Timeframe,
    chunks: Vec<Arc<Vec<Bar>>>,
    total_len: usize,
}

impl BarSeries {
    pub fn new(instrument: InstrumentId, timeframe: Timeframe) -> Self {
        Self {
            instrument,
            timeframe,
            chunks: Vec::new(),
            total_len: 0,
        }
    }

    pub fn from_bars(
        instrument: InstrumentId,
        timeframe: Timeframe,
        bars: Vec<Bar>,
    ) -> GalerResult<Self> {
        let mut series = Self::new(instrument, timeframe);
        for bar in bars {
            series.push(bar)?;
        }
        Ok(series)
    }

    pub fn len(&self) -> usize {
        self.total_len
    }

    pub fn is_empty(&self) -> bool {
        self.total_len == 0
    }

    pub fn last(&self) -> Option<Bar> {
        self.chunks.last().and_then(|c| c.last().copied())
    }

    pub fn get(&self, index: usize) -> Option<Bar> {
        if index >= self.total_len {
            return None;
        }
        let chunk_idx = index / CHUNK_LEN;
        let offset = index % CHUNK_LEN;
        self.chunks.get(chunk_idx)?.get(offset).copied()
    }

    /// Appends a new bar or updates the tail bar if `bar.time_ms == last.time_ms`.
    pub fn push(&mut self, bar: Bar) -> GalerResult<()> {
        if let Some(prev) = self.last() {
            if bar.time_ms < prev.time_ms {
                return Err(GalerError::InvalidInput(format!(
                    "out-of-order bar timestamp {} < {}",
                    bar.time_ms, prev.time_ms
                )));
            }
            if bar.time_ms == prev.time_ms
                && let Some(tail_arc) = self.chunks.last_mut() {
                    let tail = Arc::make_mut(tail_arc);
                    if let Some(slot) = tail.last_mut() {
                        *slot = bar;
                        return Ok(());
                    }
                }
        }

        let needs_new_chunk = self.chunks.last().is_none_or(|c| c.len() >= CHUNK_LEN);
        if needs_new_chunk {
            let mut chunk = Vec::with_capacity(CHUNK_LEN);
            chunk.push(bar);
            self.chunks.push(Arc::new(chunk));
        } else if let Some(tail_arc) = self.chunks.last_mut() {
            Arc::make_mut(tail_arc).push(bar);
        }
        self.total_len = self
            .total_len
            .checked_add(1)
            .ok_or_else(|| GalerError::Overflow("bar series length overflow".to_owned()))?;
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = Bar> + '_ {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.iter().copied())
    }

    /// Returns a bounded slice of bars `[start..end)` safely without panicking.
    pub fn slice(&self, start: usize, end: usize) -> Vec<Bar> {
        let clamped_start = start.min(self.total_len);
        let clamped_end = end.min(self.total_len);
        if clamped_start >= clamped_end {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(clamped_end.saturating_sub(clamped_start));
        for idx in clamped_start..clamped_end {
            if let Some(bar) = self.get(idx) {
                out.push(bar);
            }
        }
        out
    }

    /// Returns bars whose timestamps fall within `[from_ms, to_ms]`.
    pub fn range_by_time(&self, from_ms: i64, to_ms: i64) -> Vec<Bar> {
        if from_ms > to_ms {
            return Vec::new();
        }
        self.iter()
            .filter(|b| b.time_ms >= from_ms && b.time_ms <= to_ms)
            .collect()
    }

    /// Transforms the series to Heikin Ashi bars deterministically.
    pub fn to_heikin_ashi(&self) -> Vec<Bar> {
        let mut out = Vec::with_capacity(self.total_len);
        let mut prev_ha_open = 0.0_f64;
        let mut prev_ha_close = 0.0_f64;
        for (idx, b) in self.iter().enumerate() {
            let ha_close = (b.open + b.high + b.low + b.close) * 0.25;
            let ha_open = if idx == 0 {
                (b.open + b.close) * 0.5
            } else {
                (prev_ha_open + prev_ha_close) * 0.5
            };
            let ha_high = b.high.max(ha_open).max(ha_close);
            let ha_low = b.low.min(ha_open).min(ha_close);
            prev_ha_open = ha_open;
            prev_ha_close = ha_close;
            out.push(Bar {
                time_ms: b.time_ms,
                open: ha_open,
                high: ha_high,
                low: ha_low,
                close: ha_close,
                volume: b.volume,
            });
        }
        out
    }

    /// Computes `(min_low, max_high)` over a bar slice.
    pub fn price_bounds(bars: &[Bar]) -> Option<(f64, f64)> {
        let first = bars.first()?;
        let mut min_p = first.low;
        let mut max_p = first.high;
        for b in bars.iter().skip(1) {
            if b.low < min_p {
                min_p = b.low;
            }
            if b.high > max_p {
                max_p = b.high;
            }
        }
        Some((min_p, max_p))
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn cow_chunking_and_upsert_work() {
        let id = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut series = BarSeries::new(id, Timeframe::M15);
        for i in 0..300_i64 {
            let p = 60_000.0 + (i as f64) * 5.0;
            series
                .push(Bar::new(i * 900_000, p, p + 10.0, p - 10.0, p + 2.0, 12.0).unwrap())
                .unwrap();
        }
        assert_eq!(series.len(), 300);
        assert_eq!(series.chunk_count(), 2);

        let cloned = series.clone();
        // Mutating tail updates cloned independently via Arc::make_mut
        series
            .push(Bar::new(299 * 900_000, 61_495.0, 62_000.0, 61_400.0, 61_900.0, 99.0).unwrap())
            .unwrap();
        assert_eq!(series.len(), 300);
        assert!((series.last().unwrap().close - 61_900.0).abs() < 1e-6);
        assert!((cloned.last().unwrap().close - 61_497.0).abs() < 1e-6);
    }
}
