use crate::{decoder, Message, State};
use anyhow::Result;
use std::{io::{BufRead, BufReader, Read}, time::Duration};

pub fn herhaal(st: &State, node: &str, lees: impl Fn() -> Result<()>) {
    loop {
        if let Err(e) = lees() { tracing::warn!("{node}: {e:#}; nieuwe poging over vijf seconden"); }
        st.status(node, false, None);
        std::thread::sleep(Duration::from_secs(5));
    }
}

pub fn rtl(st: &State, ppm: i32, gain: Option<f32>) -> Result<()> {
    crate::opslag::radio::luister(ppm,gain, |m| st.binnen(m), |_| st.status("rtl",true,None))
}

pub fn serie(st: &State, pad: &str) -> Result<()> {
    let port = serialport::new(pad,115200).timeout(Duration::from_secs(30)).open()?;
    let mut lezer = BufReader::new(port);
    st.status("serie", true, None);
    let mut regel = Vec::new();
    loop {
        match lezer.by_ref().take(16384).read_until(b'\n', &mut regel) {
            Ok(0) => anyhow::bail!("verbinding gesloten"),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => st.status("serie", true, None),
            Err(e) => return Err(e.into()),
            Ok(_) => {
                if let decoder::Line::Page(page) = decoder::parse_line(String::from_utf8_lossy(&regel).trim()) {
                    let (d,prio) = decoder::classify(&page.msg);
                    st.binnen(Message { node: "serie".into(), received_at: chrono::Utc::now().to_rfc3339(),
                        discipline: d.into(), prio, page });
                }
                regel.clear();
            }
        }
        anyhow::ensure!(regel.len() < 16384, "te lange regel");
    }
}
