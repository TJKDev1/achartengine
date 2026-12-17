//! Wasmtime integration tests for first-party and fixture plugins whose native code is tested
//! without linking wasmtime.

#[cfg(test)]
mod plugins {
    mod bar_replay;
    mod candles;
    mod ema;
    mod histogram;
    mod line;
    mod random_walk;
    mod sma;
    mod trendline;
}
