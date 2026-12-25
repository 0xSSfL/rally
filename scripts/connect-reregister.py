#!/usr/bin/env python3
"""Re-register this machine's existing relay device and refresh its token in place.

The relay keeps its token map **in memory** (`relay.rs::register` inserts into a
`HashMap` and nothing persists), so restarting `rally relay` invalidates every token every
machine saved. Nothing re-registers on a 401 either — the heartbeat just skips the account
(`presence.rs`), so the symptom is a silent `no devices on this account yet` rather than an
error.

This re-registers with the **same** device id and public key the config already holds, so
the identity other machines trust does not change; only the token does. The secret is never
sent — the relay only ever sees the public key.

usage:
  connect-reregister.py [--config ~/.config/rally/connect.json] [--relay http://…]
"""
import argparse
import json
import os
import sys
import urllib.request


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", default=os.path.expanduser("~/.config/rally/connect.json"))
    ap.add_argument("--relay", default=None)
    a = ap.parse_args()

    with open(a.config) as f:
        cfg = json.load(f)
    relay = (a.relay or cfg["relay"]).rstrip("/")

    groups = [{"account": cfg["account"], "device": cfg["device"], "secret": cfg["secret"], "token": cfg["token"]}]
    groups += cfg.get("extra") or []

    for g in groups:
        body = json.dumps({"account": g["account"], "device": g["device"]}).encode()
        req = urllib.request.Request(
            relay + "/v1/register", data=body, headers={"content-type": "application/json"}, method="POST"
        )
        with urllib.request.urlopen(req, timeout=15) as r:
            g["token"] = json.load(r)["token"]
        print(f"{g['account']}: {g['device']['id']} ({g['device']['name']}) token refreshed")

    # Write back in the config's own shape: primary first, then `extra`.
    out = {
        "relay": cfg["relay"],
        "account": groups[0]["account"],
        "device": groups[0]["device"],
        "secret": groups[0]["secret"],
        "token": groups[0]["token"],
    }
    if len(groups) > 1:
        out["extra"] = [{"account": g["account"], "device": g["device"], "secret": g["secret"], "token": g["token"]} for g in groups[1:]]
    tmp = a.config + ".tmp"
    with open(tmp, "w") as f:
        json.dump(out, f, indent=2)
    os.replace(tmp, a.config)
    return 0


if __name__ == "__main__":
    sys.exit(main())
