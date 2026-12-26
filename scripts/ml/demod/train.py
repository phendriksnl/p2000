#!/usr/bin/env python3
"""Trainingsscript voor de FLEX 1D-CNN ML-demodulator (complexe IQ 25,6 kS/s -> zachte bits LLR).

Ontwerp: docs/flex-decoder/ML-DEMODULATOR.md §4.
- Invoer: [B, 3, T] (I, Q, genormaliseerde FM-discriminator), 16 samples/symbool.
- Uitvoer:
  - 2-FSK (`--niveaus 2`, standaard voor P2000 1600/2): [B, T/16] logits (LLR per symbool).
  - 4-FSK (`--niveaus 4`, voorbereiding 1600/4 & 3200/4): [B, 4, T/16] logits (4 symboolklassen).
- Export:
  - float32 `model.bin` + `model.json` voor de Rust-crate `flex-ml` (zonder runtime-deps);
  - optioneel (`--int8`) symmetrisch gekwantiseerde `model_int8.bin` + `model_int8.json` (TinyML).

Gebruik:
  python3 scripts/ml/demod/train.py --droog                        # architectuur + parametertelling (zonder dataset)
  python3 scripts/ml/demod/train.py --droog --niveaus 4            # 4-FSK-vorm controleren
  python3 scripts/ml/demod/train.py --data /pad/set --batch 32     # trainen op voorbereide .npz-frames
  python3 scripts/ml/demod/train.py --data /pad/set --int8         # inclusief int8 TinyML-export
"""

import argparse
import glob
import json
import os
import sys


def bouw_model(torch, kanalen: int = 40, niveaus: int = 2, sps: int = 16):
    nn = torch.nn
    uit_kanalen = 1 if niveaus == 2 else 4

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
        def __init__(self, c: int = 40, sps: int = 16, uit: int = 1):
            super().__init__()
            self.uit = uit
            self.in_conv = nn.Conv1d(3, c, kernel_size=7, padding=3)
            self.act = nn.ReLU()
            self.blokken = nn.Sequential(
                ResBlok(c, 1),
                ResBlok(c, 2),
                ResBlok(c, 4),
                ResBlok(c, 1),
            )
            # Downsample van `sps` samples/symbool naar 1 logit(vector)/symbool
            self.kop = nn.Conv1d(c, uit, kernel_size=sps, stride=sps)

        def forward(self, x):
            h = self.act(self.in_conv(x))
            h = self.blokken(h)
            y = self.kop(h)
            return y.squeeze(1) if self.uit == 1 else y

    return FlexDemodNet(kanalen, sps=sps, uit=uit_kanalen)


def exporteer_model(model, out_dir: str, kanalen: int, niveaus: int, sps: int = 16, int8: bool = False):
    import numpy as np
    os.makedirs(out_dir, exist_ok=True)
    meta = {
        "architectuur": "FlexDemodNet-v1",
        "kanalen": kanalen,
        "in_kanalen": 3,
        "niveaus": niveaus,
        "sps": sps,
        "lagen": [],
    }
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
    print(f"Geëxporteerd naar {out_dir}/model.bin ({offset * 4 / 1024:.1f} KB float32) + model.json")

    if int8:
        meta_q = dict(meta, kwantisatie="symmetrisch-int8-per-laag", lagen=[])
        q_chunks = []
        q_offset = 0
        for naam, tensor in model.state_dict().items():
            arr = tensor.detach().cpu().numpy().astype(np.float32)
            max_abs = float(np.max(np.abs(arr)))
            schaal = max_abs / 127.0 if max_abs > 0.0 else 1.0
            q = np.clip(np.round(arr / schaal), -127, 127).astype(np.int8)
            meta_q["lagen"].append({
                "naam": naam,
                "shape": list(q.shape),
                "offset": q_offset,
                "len": int(q.size),
                "schaal": schaal,
            })
            q_chunks.append(q.reshape(-1))
            q_offset += int(q.size)
        with open(os.path.join(out_dir, "model_int8.bin"), "wb") as f:
            for ch in q_chunks:
                f.write(ch.tobytes())
        with open(os.path.join(out_dir, "model_int8.json"), "w", encoding="utf-8") as f:
            json.dump(meta_q, f, indent=2)
        print(f"Geëxporteerd naar {out_dir}/model_int8.bin ({q_offset / 1024:.1f} KB int8) + model_int8.json")


def maak_invoer(np, z):
    """Maakt [3, T] array met I, Q en genormaliseerde FM-discriminator."""
    disc = np.angle(z[1:] * np.conj(z[:-1]))
    disc = np.concatenate(([0.0], disc)).astype(np.float32) / np.pi
    return np.stack([z.real.astype(np.float32), z.imag.astype(np.float32), disc], axis=0)


def maak_dataset_klasse(torch, np, augmentatie_fn, sps: int, venster_sym: int, vaste_seed: int | None = None):
    class FrameDataset(torch.utils.data.Dataset):
        def __init__(self, bestanden):
            self.bestanden = bestanden

        def __len__(self):
            return len(self.bestanden)

        def __getitem__(self, i):
            d = np.load(self.bestanden[i])
            iq = d["iq"]
            bits = d["bits"].astype(np.float32)
            mask = d["masker"].astype(np.float32)
            n_sym = len(bits)
            rng = np.random.default_rng(vaste_seed + i) if vaste_seed is not None else np.random.default_rng()
            if venster_sym and n_sym > venster_sym:
                start_sym = 0 if vaste_seed is not None else int(rng.integers(0, n_sym - venster_sym + 1))
                eind_sym = start_sym + venster_sym
                iq = iq[start_sym * sps:eind_sym * sps]
                bits = bits[start_sym:eind_sym]
                mask = mask[start_sym:eind_sym]
            iq_v = augmentatie_fn(iq, rng)
            x = torch.from_numpy(maak_invoer(np, iq_v))
            return x, torch.from_numpy(bits), torch.from_numpy(mask)

    return FrameDataset


def evalueer_snr_curve(model, val_files, device, torch, np, sps: int, niveaus: int):
    """Vergelijkt klassiek (gemiddelde discriminator) met het ML-model over vaste SNR-bins."""
    from augmentatie import normaliseer_rms, voeg_awgn_toe, voeg_freq_offset_toe

    if niveaus != 2:
        print("SNR-curve evaluatie is nu alleen geïmplementeerd voor 2-FSK.")
        return
    print("SNR (dB) | klassiek BER | ML BER   | gemaskeerde bits")
    print("---------+--------------+----------+-----------------")
    model.eval()
    with torch.no_grad():
        for snr_db in (-4.0, 0.0, 2.0, 4.0, 8.0, 14.0):
            fout_kl = fout_ml = totaal = 0
            for idx, pad in enumerate(val_files[:50]):
                rng = np.random.default_rng(10_000 + idx)
                d = np.load(pad)
                iq = normaliseer_rms(d["iq"])
                iq = voeg_freq_offset_toe(iq, rng, max_hz=1500.0)
                iq = voeg_awgn_toe(iq, snr_db, rng)
                iq = normaliseer_rms(iq)
                bits = d["bits"].astype(np.int64)
                mask = d["masker"].astype(bool)
                x_np = maak_invoer(np, iq)
                # Klassiek: gemiddelde van het discriminator-kanaal per symbool
                disc_sym = x_np[2].reshape(-1, sps).mean(axis=1)
                kl = (disc_sym > 0.0).astype(np.int64)
                x = torch.from_numpy(x_np).unsqueeze(0).to(device)
                ml = (model(x).squeeze(0).cpu().numpy() > 0.0).astype(np.int64)
                n = min(len(bits), len(kl), len(ml))
                m = mask[:n]
                fout_kl += int((kl[:n][m] != bits[:n][m]).sum())
                fout_ml += int((ml[:n][m] != bits[:n][m]).sum())
                totaal += int(m.sum())
            if totaal > 0:
                print(f"{snr_db:+6.1f}   | {100.0 * fout_kl / totaal:11.2f}% | {100.0 * fout_ml / totaal:7.2f}% | {totaal}")


def main():
    p = argparse.ArgumentParser(description="FLEX 1D-CNN ML-demodulator")
    p.add_argument("--droog", action="store_true", help="Alleen architectuur en parametertelling controleren")
    p.add_argument("--kanalen", type=int, default=40)
    p.add_argument("--niveaus", type=int, choices=[2, 4], default=2, help="2-FSK (P2000) of 4-FSK")
    p.add_argument("--sps", type=int, default=16, help="Samples per symbool")
    p.add_argument("--data", help="Map met .npz-bestanden (iq complex64, bits uint8, masker uint8)")
    p.add_argument("--epochs", type=int, default=20)
    p.add_argument("--batch", type=int, default=32)
    p.add_argument("--workers", type=int, default=2)
    p.add_argument("--venster", type=int, default=512, help="Aantal symbolen per trainingsbatch (0 = heel frame)")
    p.add_argument("--lr", type=float, default=1e-3)
    p.add_argument("--int8", action="store_true", help="Exporteer ook een symmetrisch int8 TinyML-model")
    p.add_argument("--evalueer", action="store_true", help="Print SNR-curve na het trainen")
    p.add_argument("--uit", default="dist/ml-demod")
    args = p.parse_args()

    try:
        import numpy as np
        import torch
    except ImportError:
        sys.exit("PyTorch en NumPy zijn nodig voor train.py (lokaal of op een gehuurde RunPod-GPU).")

    model = bouw_model(torch, args.kanalen, niveaus=args.niveaus, sps=args.sps)
    n_params = sum(p.numel() for p in model.parameters())
    print(
        f"FlexDemodNet niveaus={args.niveaus} kanalen={args.kanalen} "
        f"parameters={n_params:,} (~{n_params * 4 / 1024:.1f} KB float32, ~{n_params / 1024:.1f} KB int8)"
    )
    if args.droog:
        x = torch.zeros(2, 3, args.sps * 128)
        y = model(x)
        print(f"Droge run OK: invoer {tuple(x.shape)} -> uitvoer {tuple(y.shape)}")
        return

    if not args.data:
        sys.exit("Geef --data <map> op, of gebruik --droog.")

    from augmentatie import verslechter

    bestanden = sorted(glob.glob(os.path.join(args.data, "*.npz")))
    if len(bestanden) < 2:
        sys.exit(f"Te weinig .npz-bestanden in {args.data} (minimaal 2 voor train/val-splitsing op tijd).")
    # Splitsing op tijd (zie ML-DEMODULATOR.md §5): eerste 80% train, laatste 20% val
    knip = max(1, int(len(bestanden) * 0.8))
    train_files, val_files = bestanden[:knip], bestanden[knip:]

    ds_train_cls = maak_dataset_klasse(torch, np, verslechter, args.sps, args.venster, vaste_seed=None)
    ds_val_cls = maak_dataset_klasse(torch, np, verslechter, args.sps, args.venster, vaste_seed=100_000)
    dl_train = torch.utils.data.DataLoader(
        ds_train_cls(train_files), batch_size=args.batch, shuffle=True, num_workers=args.workers
    )
    dl_val = torch.utils.data.DataLoader(
        ds_val_cls(val_files), batch_size=args.batch, shuffle=False, num_workers=args.workers
    )

    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    model = model.to(device)
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(1, args.epochs))

    beste_val = float("inf")
    beste_state = None
    for epoch in range(1, args.epochs + 1):
        model.train()
        tr_som = tr_n = 0
        for x, bits, mask in dl_train:
            x, bits, mask = x.to(device), bits.to(device), mask.to(device)
            logits = model(x)
            if args.niveaus == 2:
                loss_mat = torch.nn.functional.binary_cross_entropy_with_logits(logits, bits, reduction="none")
            else:
                loss_mat = torch.nn.functional.cross_entropy(logits, bits.long(), reduction="none")
            loss = (loss_mat * mask).sum() / (mask.sum() + 1e-6)
            opt.zero_grad()
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
            opt.step()
            tr_som += float(loss.item())
            tr_n += 1
        sched.step()

        model.eval()
        val_som = val_n = val_fout = val_tot = 0
        with torch.no_grad():
            for x, bits, mask in dl_val:
                x, bits, mask = x.to(device), bits.to(device), mask.to(device)
                logits = model(x)
                if args.niveaus == 2:
                    loss_mat = torch.nn.functional.binary_cross_entropy_with_logits(logits, bits, reduction="none")
                    preds = (logits > 0.0).float()
                else:
                    loss_mat = torch.nn.functional.cross_entropy(logits, bits.long(), reduction="none")
                    preds = logits.argmax(dim=1).float()
                val_som += float(((loss_mat * mask).sum() / (mask.sum() + 1e-6)).item())
                val_n += 1
                m = mask > 0.5
                val_fout += int((preds[m] != bits[m]).sum().item())
                val_tot += int(m.sum().item())

        tr_loss = tr_som / max(tr_n, 1)
        val_loss = val_som / max(val_n, 1)
        val_ber = (100.0 * val_fout / val_tot) if val_tot > 0 else 0.0
        mark = ""
        if val_loss < beste_val:
            beste_val = val_loss
            beste_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
            mark = " *"
        print(
            f"epoch {epoch:02d}/{args.epochs}  lr={sched.get_last_lr()[0]:.2e}  "
            f"train_loss={tr_loss:.4f}  val_loss={val_loss:.4f}  val_ber={val_ber:.2f}%{mark}"
        )

    if beste_state is not None:
        model.load_state_dict(beste_state)
    exporteer_model(model, args.uit, args.kanalen, niveaus=args.niveaus, sps=args.sps, int8=args.int8)
    if args.evalueer:
        evalueer_snr_curve(model, val_files, device, torch, np, sps=args.sps, niveaus=args.niveaus)


if __name__ == "__main__":
    main()
