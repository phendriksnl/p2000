#!/usr/bin/env python3
"""Controleer de statische webserver met een virtuele T-Echo, zonder radio of bestaande database."""
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import time
import urllib.request

root = pathlib.Path(__file__).resolve().parents[1]
exe = root / "target/x86_64-unknown-linux-musl/release/p2000"
with tempfile.TemporaryDirectory() as tmp:
    master, slave = os.openpty()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        adres = "127.0.0.1:" + str(sock.getsockname()[1])
    pathlib.Path(tmp, "p2000.toml").write_text(f"""
luister = "{adres}"
database = "test.db"
bewaardagen = 7
serieel = "{os.ttyname(slave)}"
mcp = true
""")
    def haal(pad, data=None, headers=None):
        req = urllib.request.Request("http://" + adres + pad, data, headers or {})
        return urllib.request.urlopen(req, timeout=4)

    def vraag(methode, **params):
        rpc = dict(jsonrpc="2.0", id=1, method=methode, params=params)
        return json.load(haal("/mcp", json.dumps(rpc).encode(), {"Content-Type": "application/json"}))["result"]

    server = subprocess.Popen([exe], cwd=tmp)
    try:
        for _ in range(60):
            if server.poll() is not None:
                raise RuntimeError("opstarten mislukt")
            try:
                if json.load(haal("/api/nodes")):
                    break
            except OSError:
                pass
            time.sleep(.05)
        else:
            raise RuntimeError("seriële poort niet geopend")
        for pad in ["/", "/app/", "/sw.js", "/manifest.json", "/p2000-ui.js"]:
            assert haal(pad).read()
        wasm = "/p2000-ui_bg.wasm"
        assert haal(wasm).read()[:4] == b"\0asm"
        assert haal(wasm, headers={"Accept-Encoding": "br"}).headers["Content-Encoding"] == "br"
        with haal("/api/sse") as stream:
            assert b"hallo" in stream.readline()
            os.write(master, b'{"msg":"P 1 Oefenstad gebouwbrand","capcodes":[9000100],"type":"alpha"}\n')
            while line := stream.readline():
                if b'"type":"melding"' in line:
                    break
            else:
                raise AssertionError("geen SSE-melding")
        ms = json.load(haal("/api/meldingen?zoek=gebouwbrand&capcode=9000100"))
        assert len(ms) == 1
        assert json.load(haal("/api/melding/1")) == ms[0]
        assert json.load(haal("/api/bundel/1")) == ms
        assert json.load(haal("/api/stats?uren=24"))["totaal"] == 1
        assert vraag("initialize")["serverInfo"]["name"] == "p2000"
        assert len(vraag("tools/list")["tools"]) == 5
        r = vraag("tools/call", name="zoek_meldingen", arguments={"zoek":"Oefenstad", "test":True})
        assert json.loads(r["content"][0]["text"])["aantal"] == 1
        print("OK: ingebakken web, Brotli en ongecomprimeerd, T-Echo, SSE, zoekindex, detail, bundel, stats en MCP")
    finally:
        server.terminate()
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
            raise
        os.close(master)
        os.close(slave)
