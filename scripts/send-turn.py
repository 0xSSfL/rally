#!/usr/bin/env python3
"""Send a real `chat.turn` offer over the live relay, the way the TUI's turn hook does.

`chat.turn` has no CLI — the TUI sends it from `turn_hook()` before each prompt. This drives the
same wire path from Python so the live test can exercise the real relay, the real crypto and the
real responder without needing a terminal:

  seal a `ChatFrame::Request` with X25519 + AES-256-GCM (crypto.rs), post it to the relay, then
  poll this device's own queue for the reply and decrypt it with the peer's public key.

usage:
  send-turn.py --session ses_… [--model provider/id] [--key provider=sk-…]
               [--provider-json '{"providers": {...}}'] [--config ~/.config/rally/connect.json]
"""
import argparse
import base64
import json
import os
import sys
import time
import urllib.request

from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.ciphers.aead import AESGCM


def b64d(s):
    return base64.b64decode(s.strip())


def b64e(b):
    return base64.b64encode(b).decode()


def keypair(secret_b64):
    priv = X25519PrivateKey.from_private_bytes(b64d(secret_b64))
    pub = priv.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return priv, b64e(pub)


def shared(priv, peer_pub_b64):
    peer = X25519PublicKey.from_public_bytes(b64d(peer_pub_b64))
    return priv.exchange(peer)


def seal(priv, peer_pub_b64, plain: bytes) -> str:
    nonce = os.urandom(12)
    ct = AESGCM(shared(priv, peer_pub_b64)).encrypt(nonce, plain, None)
    return b64e(nonce + ct)


def open_(priv, sender_pub_b64, ct_b64) -> bytes:
    raw = b64d(ct_b64)
    return AESGCM(shared(priv, sender_pub_b64)).decrypt(raw[:12], raw[12:], None)


def http(url, data=None, timeout=20):
    body = json.dumps(data).encode() if data is not None else None
    req = urllib.request.Request(url, data=body, headers={"content-type": "application/json"},
                                 method="POST" if data is not None else "GET")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.load(r)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", default=os.path.expanduser("~/.config/rally/connect.json"))
    ap.add_argument("--session", required=True)
    ap.add_argument("--target", required=True, help="peer device id")
    ap.add_argument("--model", default=None, help="provider/model to carry")
    ap.add_argument("--key", action="append", default=[], help="provider=sk-… credential to carry")
    ap.add_argument("--providers", default=None, help="JSON object of provider definitions to carry")
    a = ap.parse_args()

    cfg = json.load(open(a.config))
    relay = cfg["relay"].rstrip("/")
    me = cfg["device"]
    priv, my_pub = keypair(cfg["secret"])

    devices = http(f"{relay}/v1/devices?token={cfg['token']}")["devices"]
    peer = next((d for d in devices if d["id"] == a.target), None)
    if peer is None:
        print(f"peer {a.target} not on the relay; devices: {[d['id'] for d in devices]}", file=sys.stderr)
        return 2

    op = {"op": "chat.turn", "session": a.session, "ttl_secs": 60}
    creds = {}
    for pair in a.key:
        prov, _, secret = pair.partition("=")
        creds[prov] = {"type": "key", "key": secret}
    if creds:
        op["credentials"] = creds
    if a.providers:
        op["providers"] = json.loads(a.providers)
    if a.model:
        prov, _, mid = a.model.partition("/")
        op["model"] = {"id": mid, "providerID": prov}

    frame_id = f"chat-{int(time.time()*1000)}-{os.urandom(2).hex()}"
    request = {"kind": "chat.request", "id": frame_id, "op": op}
    ciphertext = seal(priv, peer["public_key"], json.dumps(request).encode())

    http(f"{relay}/v1/frame", {
        "from": me["id"], "to": peer["id"], "ciphertext": ciphertext, "id": "", "time": 0,
    })
    print(f"sent chat.turn for {a.session} to {peer['name']} ({peer['id']})")

    deadline = time.time() + 20
    while time.time() < deadline:
        frames = http(f"{relay}/v1/frames?token={cfg['token']}&device={me['id']}&peek=1")
        for fr in frames:
            if fr.get("from") != peer["id"]:
                continue
            try:
                plain = open_(priv, peer["public_key"], fr["ciphertext"])
            except Exception:
                continue
            msg = json.loads(plain)
            if msg.get("kind") == "chat.response" and msg.get("id") == frame_id:
                http(f"{relay}/v1/ack", {"token": cfg["token"], "device": me["id"], "ids": [fr["id"]]})
                print(json.dumps(msg, indent=2))
                return 0 if msg.get("ok") else 1
        time.sleep(0.3)
    print("no response within 20s", file=sys.stderr)
    return 3


if __name__ == "__main__":
    sys.exit(main())
