#!/usr/bin/env python3
"""Trainingsscript voor de FLEX 1D-CNN ML-demodulator (complexe IQ 25,6 kS/s -> zachte bits LLR).

Ontwerp: docs/flex-decoder/ML-DEMODULATOR.md §4.
- Invoer: [B, 3, T] (I, Q, genormaliseerde FM-discriminator), 16 samples/symbool.
- Uitvoer: [B, T/16] logits (2-FSK, LLR per symbool).
- Export: compacte float32 `model.bin` + `model.json` voor een latere `flex-ml` Rust-crate (geen runtime-deps).

Gebruik:
  python3 scripts/ml/demod/train.py --droog            # architectuur + parametertelling (zonder GPU/dataset)
  python3 scripts/ml/demod/train.py --data /pad/set    # trainen op voorbereide .npz-frames (alleen lokaal/tijdelijk!)
"""

import argparse
import json
import os
import sys


def bouw_model(torch, kanalen: int = 40):
    nn = torch.nn

    class ResBlok(nn.Module):
        def __init__(self, c: int, dilatie: int):
            super().__init__()
            self.conv1 = nn.Conv1d(c, c, kernel_size=5, padding=2 * dilatie, dilation=dilatie)
            self.conv2 = nn.Conv1d(c, c, kernel_size=5, padding=2 * dilatie, dilation=dilatie)
            self.act = nn.ReLU()

        def forward(self, x):
            y = self.act(self.conv1(x))
            y = self.conv2(y)
            return self.act(x + y)

    class FlexDemodNet(nn.Module):
        def __init__(self, c: int = 40, sps: int = 16):
            super().__init__()
            self.in_conv = nn.Conv1d(3, c, kernel_size=7, padding=3)
            self.act = nn.ReLU()
            self.blokken = nn.Sequential(
                ResBlok(c, 1),
                ResBlok(c, 2),
                ResBlok(c, 4),
                ResBlok(c, 1),
            )
            # Downsample van 16 samples/symbool naar 1 logit/symbool
            self.kop = nn.Conv1d(c, 1, kernel_size=sps, stride=sps)

        def forward(self, x):
            h = self.act(self.in_conv(x))
            h = self.blokken(h)
            return self.kop(h).squeeze(1)

    return FlexDemodNet(kanalen)


def exporteer_model(model, out_dir: str, kanalen: int):
    import numpy as np
    os.makedirs(out_dir, exist_ok=True)
    meta = {"architectuur": "FlexDemodNet-v1", "kanalen": kanalen, "in_kanalen": 3, "sps": 16, "lagen": []}
    chunks = []
    offset = 0
    for naam, tensor in model.state_dict().items():
        arr = tensor.detach().cpu().numpy().astype("<f4")
        meta["lagen"].append({"naam": naam, "shape": list(arr.shape), "offset": offset, "len": int(arr.size)})
        chunks.append(arr.reshape(-1))
        offset += int(arr.size)
    with open(os.path.join(out_dir, "model.bin"), "wb") as f:
        for ch in chunks:
            f.write(ch.tobytes())
    with open(os.path.join(out_dir, "model.json"), "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=2)
    print(f"Geëxporteerd naar {out_dir}/model.bin ({offset*4/1024:.1f} KB) + model.json")


def maak_invoer(np, z: "np.ndarray"):
    """Maakt [3, T] array met I, Q en genormaliseerde discriminator."""
    disc = np.angle(z[1:] * np.conj(z[:-1]))
    disc = np.concatenate(([0.0], disc)).astype(np.float32) / np.pi
    return np.stack([z.real.astype(np.float32), z.imag.astype(np.float32), disc], axis=0)


def main():
    p = argparse.ArgumentParser(description="FLEX 1D-CNN ML-demodulator")
    p.add_argument("--droog", action="store_true", help="Alleen architectuur en parametertelling controleren")
    p.add_argument("--kanalen", type=int, default=40)
    p.add_argument("--data", help="Map met .npz-bestanden (iq complex64, bits uint8, masker uint8)")
    p.add_argument("--epochs", type=int, default=20)
    p.add_argument("--uit", default="dist/ml-demod")
    args = p.parse_args()

    try:
        import torch
        import numpy as np
    except ImportError:
        sys.exit("PyTorch en NumPy zijn nodig voor train.py (lokaal of op een gehuurde RunPod-GPU).")

    model = bouw_model(torch, args.kanalen)
    n_params = sum(p.numel() for p in model.parameters())
    print(f"FlexDemodNet kanalen={args.kanalen}, parameters={n_params:,} (~{n_params*4/1024:.1f} KB float32)")
    if args.droog:
        x = torch.zeros(2, 3, 16 * 128)
        y = model(x)
        print(f"Droge run OK: invoer {tuple(x.shape)} -> uitvoer {tuple(y.shape)}")
        return

    if not args.data:
        sys.exit("Geef --data <map> op, of gebruik --droog.")

    import glob
    from augmentatie import verslechter

    bestanden = sorted(glob.glob(os.path.join(args.data, "*.npz")))
    if len(bestanden) < 2:
        sys.exit(f"Te weinig .npz-bestanden in {args.data} (minimaal 2 voor train/val-splitsing op tijd).")
    # Splitsing op tijd (zie ML-DEMODULATOR.md §5): eerste 80% train, laatste 20% val
    knip = max(1, int(len(bestanden) * 0.8))
    train_files, val_files = bestanden[:knip], bestanden[knip:]
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    model = model.to(device)
    opt = torch.optim.AdamW(model.parameters(), lr=1e-3)
    rng = np.random.default_rng(42)

    for epoch in range(1, args.epochs + 1):
        model.train()
        som, n = 0.0, 0
        for pad in train_files:
            d = np.load(pad)
            iq = verslechter(d["iq"], rng)
            x = torch.from_numpy(maak_invoer(np, iq)).unsqueeze(0).to(device)
            bits = torch.from_numpy(d["bits"].astype(np.float32)).unsqueeze(0).to(device)
            mask = torch.from_numpy(d["masker"].astype(np.float32)).unsqueeze(0).to(device)
            logits = model(x)
            loss = torch.nn.functional.binary_cross_entropy_with_logits(logits, bits, reduction="none")
            loss = (loss * mask).sum() / (mask.sum() + 1e-6)
            opt.zero_grad()
            loss.backward()
            opt.step()
            som += float(loss.item())
            n += 1
        print(f"epoch {epoch:02d}/{args.epochs}  train_bce={som/max(n,1):.4f}  val_files={len(val_files)}")

    exporteer_model(model, args.uit, args.kanalen)


if __name__ == "__main__":
    main()
