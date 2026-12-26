//! Alleen ontvangst. Het gewenste signaal ligt 25 kHz boven het afstempunt.
use anyhow::{Context, Result};
use p2000_model::Message;
use rtlsdr_nusb::{Device, GainConfig, MaybeFuture};
use std::time::{Duration, Instant};
pub use flex_decoder::Modi;

pub fn luister(ppm: i32, gain: Option<f32>, mut bericht: impl FnMut(Message), mut actief: impl FnMut(Modi)) -> Result<()> {
    anyhow::ensure!((-200..=200).contains(&ppm), "ppm buiten bereik");
    anyhow::ensure!(gain.is_none_or(|g| (0.0..=52.5).contains(&g)), "gain buiten bereik");
    let device = Device::builder().raw_iq().frequency_hz(169_625_000).sample_rate_hz(1_024_000)
        .correction_ppm(ppm).gain(gain.map(GainConfig::Manual).unwrap_or_default()).open().wait()?;
    let mut rx = device.rx_stream()?;
    let mut decoder = flex_decoder::Decoder::nieuw(1_024_000,25_000.).map_err(anyhow::Error::msg)?;
    rx.start().wait()?;
    let mut laatst = Instant::now();
    let mut modi = Modi::default();
    actief(modi);
    loop {
        let blok = rx.next_block(Some(Duration::from_secs(5))).wait()?.context("geen IQ ontvangen")?;
        let oud = modi;
        decoder.cu8(blok.raw_bytes(), "rtl", &mut modi, |v| {
            if let Ok(m) = serde_json::from_value(v) { bericht(m); }
        });
        if oud != modi || laatst.elapsed().as_secs() >= 30 {
            actief(modi);
            laatst = Instant::now();
        }
    }
}
