//! Zero-dependency inferentie voor `FlexDemodNet-v1` (zie `scripts/ml/demod/train.py`).
//!
//! Laadt `model.bin` + `model.json` (float32 little-endian) of `model_int8.bin` + `model_int8.json`
//! (symmetrisch gekwantiseerd int8 per laag). Gebruikt dezelfde `[3, T]` invoeropbouw als tijdens
//! training: RMS-genormaliseerde `I`, `Q` en genormaliseerde FM-discriminator (`arg(z[t] * conj(z[t-1])) / π`).

use std::f32::consts::PI;
use std::fs;
use std::path::Path;

const IN_KANALEN: usize = 3;
const RES_DILATIES: [usize; 4] = [1, 2, 4, 1];

/// Eén 1D-convolutielaag in layout `[out_c, in_c, k]`.
#[derive(Debug, Clone)]
struct Conv1d {
    in_c: usize,
    out_c: usize,
    k: usize,
    pad: usize,
    stride: usize,
    dilatie: usize,
    gewichten: Vec<f32>,
    bias: Vec<f32>,
}

impl Conv1d {
    fn vooruit(&self, x: &[f32], len: usize, relu: bool) -> (Vec<f32>, usize) {
        let uit_len = (len + 2 * self.pad - self.dilatie * (self.k - 1) - 1) / self.stride + 1;
        let mut y = vec![0.0f32; self.out_c * uit_len];
        for oc in 0..self.out_c {
            let b = self.bias[oc];
            let w_oc = &self.gewichten[oc * self.in_c * self.k..(oc + 1) * self.in_c * self.k];
            let y_oc = &mut y[oc * uit_len..(oc + 1) * uit_len];
            for (t_uit, slot) in y_oc.iter_mut().enumerate() {
                let mut som = b;
                let base = t_uit * self.stride;
                for ic in 0..self.in_c {
                    let x_ic = &x[ic * len..(ic + 1) * len];
                    let w_ic = &w_oc[ic * self.k..(ic + 1) * self.k];
                    for (ki, &w) in w_ic.iter().enumerate() {
                        let t_in = base + ki * self.dilatie;
                        if t_in >= self.pad {
                            let ti = t_in - self.pad;
                            if ti < len {
                                som += x_ic[ti] * w;
                            }
                        }
                    }
                }
                *slot = if relu && som < 0.0 { 0.0 } else { som };
            }
        }
        (y, uit_len)
    }
}

#[derive(Debug, Clone)]
struct ResBlok {
    conv1: Conv1d,
    conv2: Conv1d,
}

impl ResBlok {
    fn vooruit(&self, x: &[f32], len: usize) -> Vec<f32> {
        let (h, h_len) = self.conv1.vooruit(x, len, true);
        let (mut y, _) = self.conv2.vooruit(&h, h_len, false);
        for (yv, &xv) in y.iter_mut().zip(x.iter()) {
            let s = *yv + xv;
            *yv = if s < 0.0 { 0.0 } else { s };
        }
        y
    }
}

/// Geladen `FlexDemodNet-v1` voor 2-FSK (uitvoer = 1 LLR-logit per symbool).
#[derive(Debug, Clone)]
pub struct Model {
    pub kanalen: usize,
    pub sps: usize,
    in_conv: Conv1d,
    blokken: Vec<ResBlok>,
    kop: Conv1d,
}

/// Minimale JSON-hulpfunctie voor `model.json` / `model_int8.json` (zonder externe crates).
fn zoek_getal(json: &str, sleutel: &str) -> Option<usize> {
    let patroon = format!("\"{sleutel}\"");
    let pos = json.find(&patroon)?;
    let rest = json[pos + patroon.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let eind = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..eind].parse().ok()
}

fn zoek_laag(json: &str, naam: &str) -> Option<(usize, usize, Option<f32>)> {
    let patroon = format!("\"{naam}\"");
    let pos = json.find(&patroon)?;
    let blok = &json[pos..];
    let eind_blok = blok.find('}').unwrap_or(blok.len());
    let sectie = &blok[..eind_blok];
    let offset = zoek_getal(sectie, "offset")?;
    let len = zoek_getal(sectie, "len")?;
    let schaal = sectie.find("\"schaal\"").and_then(|p| {
        let rest = sectie[p + "\"schaal\"".len()..].trim_start();
        let rest = rest.strip_prefix(':')?.trim_start();
        let eind = rest
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
            .unwrap_or(rest.len());
        rest[..eind].parse::<f32>().ok()
    });
    Some((offset, len, schaal))
}

impl Model {
    /// Laadt het model uit een map (met `model.bin` + `model.json`, of `model_int8.bin` + `model_int8.json`).
    pub fn laad_map(dir: &Path) -> Result<Self, String> {
        let f32_bin = dir.join("model.bin");
        let f32_json = dir.join("model.json");
        if f32_bin.exists() && f32_json.exists() {
            return Self::laad_bestanden(&f32_bin, &f32_json);
        }
        let q_bin = dir.join("model_int8.bin");
        let q_json = dir.join("model_int8.json");
        if q_bin.exists() && q_json.exists() {
            return Self::laad_bestanden(&q_bin, &q_json);
        }
        Err(format!("geen model.bin/model.json of model_int8.* gevonden in {}", dir.display()))
    }

    /// Laadt het model uit expliciete `.bin` en `.json` bestanden (detecteert int8 automatisch via `kwantisatie`).
    pub fn laad_bestanden(bin_pad: &Path, json_pad: &Path) -> Result<Self, String> {
        let json = fs::read_to_string(json_pad)
            .map_err(|e| format!("kan {} niet lezen: {e}", json_pad.display()))?;
        let raw = fs::read(bin_pad)
            .map_err(|e| format!("kan {} niet lezen: {e}", bin_pad.display()))?;
        Self::uit_geheugen(&raw, &json)
    }

    /// Bouwt het model uit ruwe bytes en de bijbehorende JSON-metadata.
    pub fn uit_geheugen(raw: &[u8], json: &str) -> Result<Self, String> {
        let kanalen = zoek_getal(json, "kanalen").ok_or("kanalen ontbreekt in model.json")?;
        let in_k = zoek_getal(json, "in_kanalen").unwrap_or(IN_KANALEN);
        let niveaus = zoek_getal(json, "niveaus").unwrap_or(2);
        let sps = zoek_getal(json, "sps").ok_or("sps ontbreekt in model.json")?;
        if in_k != IN_KANALEN {
            return Err(format!("verwachtte in_kanalen={IN_KANALEN}, kreeg {in_k}"));
        }
        if niveaus != 2 {
            return Err(format!("alleen 2-FSK wordt nu ondersteund (kreeg niveaus={niveaus})"));
        }
        let is_int8 = json.contains("symmetrisch-int8-per-laag");

        let lees_tensor = |naam: &str, verwacht: usize| -> Result<Vec<f32>, String> {
            let (offset, len, schaal) = zoek_laag(json, naam)
                .ok_or_else(|| format!("laag {naam:?} ontbreekt in metadata"))?;
            if len != verwacht {
                return Err(format!("laag {naam:?}: verwachtte len={verwacht}, kreeg {len}"));
            }
            if is_int8 {
                let s = schaal.ok_or_else(|| format!("laag {naam:?} mist schaalfactor"))?;
                let eind = offset.checked_add(len).ok_or("overflow")?;
                if eind > raw.len() {
                    return Err(format!("laag {naam:?} valt buiten model_int8.bin"));
                }
                Ok(raw[offset..eind].iter().map(|&b| (b as i8) as f32 * s).collect())
            } else {
                let b_off = offset.checked_mul(4).ok_or("overflow")?;
                let b_len = len.checked_mul(4).ok_or("overflow")?;
                let eind = b_off.checked_add(b_len).ok_or("overflow")?;
                if eind > raw.len() {
                    return Err(format!("laag {naam:?} valt buiten model.bin"));
                }
                let mut v = Vec::with_capacity(len);
                for ch in raw[b_off..eind].as_chunks::<4>().0 {
                    v.push(f32::from_le_bytes(*ch));
                }
                Ok(v)
            }
        };

        let in_conv = Conv1d {
            in_c: IN_KANALEN,
            out_c: kanalen,
            k: 7,
            pad: 3,
            stride: 1,
            dilatie: 1,
            gewichten: lees_tensor("in_conv.weight", kanalen * IN_KANALEN * 7)?,
            bias: lees_tensor("in_conv.bias", kanalen)?,
        };

        let mut blokken = Vec::with_capacity(RES_DILATIES.len());
        for (i, &dil) in RES_DILATIES.iter().enumerate() {
            let conv1 = Conv1d {
                in_c: kanalen,
                out_c: kanalen,
                k: 5,
                pad: 2 * dil,
                stride: 1,
                dilatie: dil,
                gewichten: lees_tensor(&format!("blokken.{i}.conv1.weight"), kanalen * kanalen * 5)?,
                bias: lees_tensor(&format!("blokken.{i}.conv1.bias"), kanalen)?,
            };
            let conv2 = Conv1d {
                in_c: kanalen,
                out_c: kanalen,
                k: 5,
                pad: 2 * dil,
                stride: 1,
                dilatie: dil,
                gewichten: lees_tensor(&format!("blokken.{i}.conv2.weight"), kanalen * kanalen * 5)?,
                bias: lees_tensor(&format!("blokken.{i}.conv2.bias"), kanalen)?,
            };
            blokken.push(ResBlok { conv1, conv2 });
        }

        let kop = Conv1d {
            in_c: kanalen,
            out_c: 1,
            k: sps,
            stride: sps,
            pad: 0,
            dilatie: 1,
            gewichten: lees_tensor("kop.weight", kanalen * sps)?,
            bias: lees_tensor("kop.bias", 1)?,
        };

        Ok(Self {
            kanalen,
            sps,
            in_conv,
            blokken,
            kop,
        })
    }

    /// Inferentie op complexe basisband-IQ `(re, im)`: geeft `iq.len() / sps` zachte LLR-logits terug.
    ///
    /// Positief = bit 1 (datapolariteit), negatief = bit 0. Exact gelijk aan `train.py::maak_invoer`
    /// en `augmentatie.py::normaliseer_rms`.
    pub fn verwerk(&self, iq: &[(f32, f32)]) -> Vec<f32> {
        let t = iq.len();
        if t < self.sps {
            return Vec::new();
        }
        // RMS-normalisatie
        let mut p_som = 0.0f64;
        for &(re, im) in iq {
            p_som += (re as f64) * (re as f64) + (im as f64) * (im as f64);
        }
        let rms = ((p_som / t as f64) + 1e-12).sqrt() as f32;
        let inv = 1.0 / rms;

        // Bouw vlakke [3, T] buffer: I, Q, discriminator / pi
        let mut x = vec![0.0f32; IN_KANALEN * t];
        let mut prev_re = iq[0].0 * inv;
        let mut prev_im = iq[0].1 * inv;
        x[0] = prev_re;
        x[t] = prev_im;
        x[2 * t] = 0.0;
        for i in 1..t {
            let re = iq[i].0 * inv;
            let im = iq[i].1 * inv;
            x[i] = re;
            x[t + i] = im;
            // z[i] * conj(z[i-1])
            let cr = re * prev_re + im * prev_im;
            let ci = im * prev_re - re * prev_im;
            x[2 * t + i] = ci.atan2(cr) / PI;
            prev_re = re;
            prev_im = im;
        }

        let (mut h, h_len) = self.in_conv.vooruit(&x, t, true);
        for b in &self.blokken {
            h = b.vooruit(&h, h_len);
        }
        let (y, _) = self.kop.vooruit(&h, h_len, false);
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conv1d_en_meta_parser_werken() {
        let meta = r#"{"kanalen":2,"in_kanalen":3,"niveaus":2,"sps":16,"lagen":[{"naam":"in_conv.weight","offset":0,"len":42}]}"#;
        assert_eq!(zoek_getal(meta, "kanalen"), Some(2));
        assert_eq!(zoek_getal(meta, "sps"), Some(16));
        assert_eq!(zoek_laag(meta, "in_conv.weight"), Some((0, 42, None)));
    }

    #[test]
    fn model_int8_uitvoer_lengte_klopt() {
        let c = 2usize;
        let sps = 4usize;
        let mut lagen = Vec::new();
        let mut raw = Vec::new();
        let mut voeg_toe = |naam: &str, len: usize| {
            let off = raw.len();
            raw.extend(std::iter::repeat_n(1u8, len));
            lagen.push(format!(
                r#"{{"naam":"{naam}","offset":{off},"len":{len},"schaal":0.01}}"#
            ));
        };
        voeg_toe("in_conv.weight", c * 3 * 7);
        voeg_toe("in_conv.bias", c);
        for i in 0..4 {
            voeg_toe(&format!("blokken.{i}.conv1.weight"), c * c * 5);
            voeg_toe(&format!("blokken.{i}.conv1.bias"), c);
            voeg_toe(&format!("blokken.{i}.conv2.weight"), c * c * 5);
            voeg_toe(&format!("blokken.{i}.conv2.bias"), c);
        }
        voeg_toe("kop.weight", c * sps);
        voeg_toe("kop.bias", 1);

        let json = format!(
            r#"{{"architectuur":"FlexDemodNet-v1","kanalen":{c},"in_kanalen":3,"niveaus":2,"sps":{sps},"kwantisatie":"symmetrisch-int8-per-laag","lagen":[{}]}}"#,
            lagen.join(",")
        );
        let m = Model::uit_geheugen(&raw, &json).unwrap();
        let iq: Vec<(f32, f32)> = (0..sps * 16).map(|i| ((i as f32 * 0.2).cos(), (i as f32 * 0.2).sin())).collect();
        let y = m.verwerk(&iq);
        assert_eq!(y.len(), 16);
        assert!(y.iter().all(|v| v.is_finite()));
    }
}
