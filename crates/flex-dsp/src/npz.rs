//! Minimale, ongecomprimeerde `.npy`/`.npz`-schrijver zonder externe afhankelijkheden.
//!
//! Een `.npz`-bestand is een standaard ZIP-archief (`STORED`, zonder compressie) met `.npy`-bestanden
//! (NumPy v1.0). Zo kan `flex-label` direct datasets schrijven die `numpy.load()` in
//! `scripts/ml/demod/train.py` inleest, zonder extra crates of Python-conversiestap.

use std::io::{self, Write};

/// Bereken CRC-32 (IEEE 802.3, zelfde als ZIP/zlib).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Bouw een `.npy` (v1.0) bytebuffer voor een 1D-array met `descr` (bijv. `"<c8"` of `"|u1"`).
fn maak_npy(descr: &str, len: usize, data: &[u8]) -> Vec<u8> {
    let mut header = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': ({len},), }}");
    // Totale prefix (10 bytes + header + '\n') uitlijnen op een veelvoud van 64 bytes
    let totaal = 10 + header.len() + 1;
    let pad = (64 - (totaal % 64)) % 64;
    for _ in 0..pad {
        header.push(' ');
    }
    header.push('\n');
    let hlen = header.len() as u16;
    let mut uit = Vec::with_capacity(10 + header.len() + data.len());
    uit.extend_from_slice(b"\x93NUMPY");
    uit.extend_from_slice(&[1, 0]);
    uit.extend_from_slice(&hlen.to_le_bytes());
    uit.extend_from_slice(header.as_bytes());
    uit.extend_from_slice(data);
    uit
}

/// Maak een `.npy` voor een 1D `complex64`-array (`[re, im]` in f32 little-endian).
pub fn npy_complex64(iq: &[(f32, f32)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(iq.len() * 8);
    for &(re, im) in iq {
        bytes.extend_from_slice(&re.to_le_bytes());
        bytes.extend_from_slice(&im.to_le_bytes());
    }
    maak_npy("<c8", iq.len(), &bytes)
}

/// Maak een `.npy` voor een 1D `uint8`-array.
pub fn npy_u8(data: &[u8]) -> Vec<u8> {
    maak_npy("|u1", data.len(), data)
}

/// Schrijf meerdere `(naam, inhoud)`-paren als een ongecomprimeerd ZIP-archief (`.npz`).
pub fn schrijf_npz<W: Write>(w: &mut W, entries: &[(&str, Vec<u8>)]) -> io::Result<()> {
    struct Cd {
        naam: String,
        crc: u32,
        len: u32,
        offset: u32,
    }
    let mut cd_lijst = Vec::with_capacity(entries.len());
    let mut offset = 0u32;

    for (naam, inhoud) in entries {
        let crc = crc32(inhoud);
        let len = inhoud.len() as u32;
        let nb = naam.as_bytes();
        // Local file header
        w.write_all(&0x0403_4b50u32.to_le_bytes())?;
        w.write_all(&20u16.to_le_bytes())?; // version needed
        w.write_all(&0u16.to_le_bytes())?; // flags
        w.write_all(&0u16.to_le_bytes())?; // method: STORED
        w.write_all(&0u16.to_le_bytes())?; // mod time
        w.write_all(&0u16.to_le_bytes())?; // mod date
        w.write_all(&crc.to_le_bytes())?;
        w.write_all(&len.to_le_bytes())?; // compressed size
        w.write_all(&len.to_le_bytes())?; // uncompressed size
        w.write_all(&(nb.len() as u16).to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?; // extra len
        w.write_all(nb)?;
        w.write_all(inhoud)?;

        cd_lijst.push(Cd {
            naam: (*naam).to_string(),
            crc,
            len,
            offset,
        });
        offset = offset
            .checked_add(30 + nb.len() as u32 + len)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "npz groter dan 4 GB"))?;
    }

    let cd_start = offset;
    let mut cd_grootte = 0u32;
    for cd in &cd_lijst {
        let nb = cd.naam.as_bytes();
        w.write_all(&0x0201_4b50u32.to_le_bytes())?;
        w.write_all(&20u16.to_le_bytes())?; // version made by
        w.write_all(&20u16.to_le_bytes())?; // version needed
        w.write_all(&0u16.to_le_bytes())?; // flags
        w.write_all(&0u16.to_le_bytes())?; // method: STORED
        w.write_all(&0u16.to_le_bytes())?; // mod time
        w.write_all(&0u16.to_le_bytes())?; // mod date
        w.write_all(&cd.crc.to_le_bytes())?;
        w.write_all(&cd.len.to_le_bytes())?;
        w.write_all(&cd.len.to_le_bytes())?;
        w.write_all(&(nb.len() as u16).to_le_bytes())?;
        w.write_all(&0u16.to_le_bytes())?; // extra len
        w.write_all(&0u16.to_le_bytes())?; // comment len
        w.write_all(&0u16.to_le_bytes())?; // disk start
        w.write_all(&0u16.to_le_bytes())?; // internal attrs
        w.write_all(&0u32.to_le_bytes())?; // external attrs
        w.write_all(&cd.offset.to_le_bytes())?;
        w.write_all(nb)?;
        cd_grootte += 46 + nb.len() as u32;
    }

    // End of central directory
    let aantal = cd_lijst.len() as u16;
    w.write_all(&0x0605_4b50u32.to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?; // disk num
    w.write_all(&0u16.to_le_bytes())?; // cd disk
    w.write_all(&aantal.to_le_bytes())?;
    w.write_all(&aantal.to_le_bytes())?;
    w.write_all(&cd_grootte.to_le_bytes())?;
    w.write_all(&cd_start.to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?; // comment len
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_bekende_testvector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn npy_heeft_geldige_header_en_uitlijning() {
        let buf = npy_u8(&[0, 1, 1, 0]);
        assert_eq!(&buf[..6], b"\x93NUMPY");
        assert_eq!(&buf[6..8], &[1, 0]);
        let hlen = u16::from_le_bytes([buf[8], buf[9]]) as usize;
        assert_eq!((10 + hlen) % 64, 0);
        assert_eq!(&buf[10 + hlen..], &[0, 1, 1, 0]);
    }

    #[test]
    fn npz_eindigt_met_eocd() {
        let mut out = Vec::new();
        let entries = [
            ("iq.npy", npy_complex64(&[(1.0, -0.5), (0.25, 0.75)])),
            ("bits.npy", npy_u8(&[1, 0])),
            ("masker.npy", npy_u8(&[1, 1])),
        ];
        schrijf_npz(&mut out, &entries).unwrap();
        assert_eq!(&out[..4], &0x0403_4b50u32.to_le_bytes());
        let eocd = out.len() - 22;
        assert_eq!(&out[eocd..eocd + 4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([out[eocd + 10], out[eocd + 11]]), 3);
    }
}
