//! Publiceren op Zenoh: `<prefix>/<node>/msg` (de payload van [`crate::uitvoer::payload`]) en
//! `<prefix>/<node>/status`, net als p2000coremp135. p2000-web abonneert op `<prefix>/*/msg` en voegt kopieën
//! van hetzelfde bericht van verschillende ontvangers samen.
//!
//! Als client naar een router (`--zenoh tcp/<router>:7447`); blokkerende API, geen eigen async-runtime nodig.

use serde_json::Value;

#[cfg(feature = "zenoh")]
pub struct Zenoh {
    sessie: zenoh::Session,
    prefix: String,
}

#[cfg(feature = "zenoh")]
impl Zenoh {
    pub fn open(routers: &[String], prefix: &str) -> Result<Self, String> {
        use zenoh::Wait;
        let mut cfg = zenoh::Config::default();
        let zet = |cfg: &mut zenoh::Config, k: &str, v: String| {
            cfg.insert_json5(k, &v)
                .map_err(|e| format!("zenoh {k}: {e}"))
        };
        zet(&mut cfg, "mode", "\"client\"".into())?;
        zet(&mut cfg, "listen/endpoints", "[]".into())?;
        zet(
            &mut cfg,
            "connect/endpoints",
            serde_json::to_string(routers).map_err(|e| e.to_string())?,
        )?;
        let sessie = zenoh::open(cfg)
            .wait()
            .map_err(|e| format!("zenoh open: {e}"))?;
        Ok(Self {
            sessie,
            prefix: prefix.trim_end_matches('/').to_string(),
        })
    }

    fn put(&self, sleutel: &str, v: &Value) {
        use zenoh::Wait;
        use zenoh::bytes::Encoding;
        if let Err(e) = self
            .sessie
            .put(sleutel, v.to_string())
            .encoding(Encoding::APPLICATION_JSON)
            .wait()
        {
            eprintln!("zenoh put {sleutel}: {e}");
        }
    }

    /// Bericht op `<prefix>/<node>/msg` (node uit de payload).
    pub fn bericht(&self, p: &Value) {
        let node = p["node"].as_str().unwrap_or("sdr");
        self.put(&format!("{}/{node}/msg", self.prefix), p);
    }

    pub fn status(&self, node: &str, s: &Value) {
        self.put(&format!("{}/{node}/status", self.prefix), s);
    }

    /// Even wachten zodat de laatste berichten de router bereiken, dan sluiten.
    pub fn sluit(self) {
        use zenoh::Wait;
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = self.sessie.close().wait();
    }
}

/// Zonder feature `zenoh`: `--zenoh` geeft een duidelijke fout.
#[cfg(not(feature = "zenoh"))]
pub struct Zenoh;

#[cfg(not(feature = "zenoh"))]
impl Zenoh {
    pub fn open(_: &[String], _: &str) -> Result<Self, String> {
        Err("flex-decoder is gebouwd zonder feature \"zenoh\"".into())
    }
    pub fn bericht(&self, _: &Value) {}
    pub fn status(&self, _: &str, _: &Value) {}
    pub fn sluit(self) {}
}
