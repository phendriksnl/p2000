"""Kanaalaugmentatie voor de FLEX ML-demodulator (complexe basisband-IQ op 25,6 kS/s).

Zie docs/flex-decoder/ML-DEMODULATOR.md §3. Werkt met puur NumPy zodat datasets lokaal of op een gehuurde GPU
reproduceerbaar gemaakt kunnen worden zonder extra afhankelijkheden.
"""

import numpy as np


def normaliseer_rms(z: np.ndarray) -> np.ndarray:
    rms = np.sqrt(np.mean(np.abs(z) ** 2) + 1e-12)
    return (z / rms).astype(np.complex64)


def voeg_simulcast_toe(z: np.ndarray, rng: np.random.Generator, max_vertraging_s: float = 1.0 / (4 * 1600), fs: int = 25600) -> np.ndarray:
    """Voegt 1–2 vertraagde, fasegedraaide kopieën toe (simulcast-randgebied)."""
    aantal = int(rng.integers(1, 3))
    uit = z.astype(np.complex64).copy()
    max_samp = max(1, int(round(max_vertraging_s * fs)))
    for _ in range(aantal):
        d = int(rng.integers(1, max_samp + 1))
        sterkte = float(rng.uniform(0.15, 0.9))
        fase = np.exp(1j * float(rng.uniform(0, 2 * np.pi)))
        kopie = np.zeros_like(uit)
        kopie[d:] = uit[:-d] * (sterkte * fase)
        uit += kopie
    return uit


def voeg_fading_toe(z: np.ndarray, rng: np.random.Generator) -> np.ndarray:
    """Vlakke Rice/Rayleigh-fading over het frame (langzame amplitude- en fasedraaiing)."""
    n = len(z)
    # Twee ankerpunten lineair geïnterpoleerd (lichtgewicht per-frame fading)
    k = float(rng.uniform(0.5, 4.0))
    direct = np.sqrt(k / (k + 1.0))
    diffuse_s = np.sqrt(1.0 / (k + 1.0)) / np.sqrt(2.0)
    a0 = direct + diffuse_s * (rng.normal() + 1j * rng.normal())
    a1 = direct + diffuse_s * (rng.normal() + 1j * rng.normal())
    h = np.linspace(a0, a1, n, dtype=np.complex64)
    return z * h


def voeg_freq_offset_toe(z: np.ndarray, rng: np.random.Generator, max_hz: float = 2000.0, fs: int = 25600) -> np.ndarray:
    df = float(rng.uniform(-max_hz, max_hz))
    t = np.arange(len(z), dtype=np.float64) / fs
    return (z * np.exp(1j * 2.0 * np.pi * df * t)).astype(np.complex64)


def voeg_awgn_toe(z: np.ndarray, snr_db: float, rng: np.random.Generator) -> np.ndarray:
    p_sig = float(np.mean(np.abs(z) ** 2)) + 1e-12
    p_ruis = p_sig / (10.0 ** (snr_db / 10.0))
    sigma = np.sqrt(p_ruis / 2.0)
    ruis = rng.normal(0.0, sigma, len(z)) + 1j * rng.normal(0.0, sigma, len(z))
    return (z + ruis).astype(np.complex64)


def u8_kwantiseer(z: np.ndarray, schaal: float = 0.25) -> np.ndarray:
    """Bootst de 8-bit ADC-kwantisatie en clippen van een goedkope RTL-SDR na."""
    re = np.clip(np.round(z.real * schaal * 127.0), -128.0, 127.0) / (schaal * 127.0)
    im = np.clip(np.round(z.imag * schaal * 127.0), -128.0, 127.0) / (schaal * 127.0)
    return (re + 1j * im).astype(np.complex64)


def verslechter(z: np.ndarray, rng: np.random.Generator, snr_bereik=(-5.0, 20.0), fs: int = 25600) -> np.ndarray:
    """Volledige augmentatiepijplijn voor één frame."""
    y = normaliseer_rms(z)
    if rng.random() < 0.6:
        y = voeg_simulcast_toe(y, rng, fs=fs)
    if rng.random() < 0.5:
        y = voeg_fading_toe(y, rng)
    y = voeg_freq_offset_toe(y, rng, fs=fs)
    snr_db = float(rng.uniform(snr_bereik[0], snr_bereik[1]))
    y = voeg_awgn_toe(y, snr_db, rng)
    if rng.random() < 0.4:
        y = u8_kwantiseer(y, schaal=float(rng.uniform(0.15, 0.45)))
    return normaliseer_rms(y)


if __name__ == "__main__":
    rng = np.random.default_rng(123)
    t = np.arange(2560, dtype=np.float64) / 25600.0
    test_z = np.exp(1j * 2 * np.pi * 4800.0 * t).astype(np.complex64)
    out = verslechter(test_z, rng)
    assert out.shape == test_z.shape and np.isfinite(out).all()
    print(f"augmentatie OK: shape={out.shape}, rms={np.sqrt(np.mean(np.abs(out)**2)):.3f}")
