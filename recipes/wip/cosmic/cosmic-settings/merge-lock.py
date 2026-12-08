#!/usr/bin/env python3
"""merge-lock.py SEED UPSTREAM OUT

Seed lock = a known-good crate set for the Redox libcosmic fork. Packages that
only the upstream lock has (e.g. git dependencies at their pinned revisions) are
added, so cargo doesn't resolve them to a newer, incompatible HEAD.
"""
import re
import sys

def packages(text):
    head, _, rest = text.partition("[[package]]")
    blocks = ["[[package]]" + b for b in rest.split("[[package]]")] if rest else []
    return head, blocks

def key(block):
    name = re.search(r'^name = "([^"]+)"', block, re.M).group(1)
    src = re.search(r'^source = "([^"#?]+)', block, re.M)
    return name, src.group(1) if src else None

seed_head, seed = packages(open(sys.argv[1]).read())
_, upstream = packages(open(sys.argv[2]).read())
have = {key(b) for b in seed}
# Repositories the recipes [patch] to Redox forks: their upstream pins would
# keep the patch from being used
PATCHED = ("git+https://github.com/pop-os/libcosmic",)
added = [
    b for b in upstream
    if key(b) not in have and key(b)[1] and key(b)[1].startswith("git+")
    and not key(b)[1].rstrip("/").startswith(PATCHED)
]
out = seed_head + "".join(b.rstrip("\n") + "\n\n" for b in seed + added)
open(sys.argv[3], "w").write(out)
print(f"merge-lock: {len(seed)} seed packages, {len(added)} git packages from upstream")
