"""Write /opt/opensstore/identity.json: content shas of what the opensstore image runs.

`shortshift install opensstore` reads it once and records it as the vault identity.
"""
import hashlib
import json
import os


def sha(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


ENGINE = os.environ.get("OPENSSTORE_ENGINE", "legacy")
NEXTPNR = {"legacy": "/usr/bin/nextpnr-xilinx", "himbaechel": "/usr/local/bin/nextpnr-himbaechel"}

identity = {
    "schema": 1,
    "opensstore_rev": os.environ.get("OPENSSTORE_REV", "unknown"),
    # the engine: legacy (the fork's nextpnr-xilinx) or himbaechel (Dockerfile.himbaechel)
    "nextpnr_sha256": sha(NEXTPNR[ENGINE]),
    "sstore_sha256": sha("/usr/local/bin/sstore"),
    # no chipdb: chipdbs are shortshift packages mounted at /opt/chipdb, and the
    # vault hashes the one a build used
}
# named only off the default, so a legacy image's identity bytes are unchanged
if ENGINE != "legacy":
    identity["engine"] = ENGINE

os.makedirs("/opt/opensstore", exist_ok=True)
with open("/opt/opensstore/identity.json", "w") as out:
    json.dump(identity, out, indent=1, sort_keys=True)
