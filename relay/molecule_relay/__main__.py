"""Entry point: ``python -m molecule_relay``.

Reads the 32-byte per-launch HMAC key from fd 3 and serves jobs on
stdio until stdin closes. Exit code 2 if fd 3 is absent or the key
is short; 0 on clean stdin close.
"""

from __future__ import annotations

import sys

from molecule_relay.worker import main

if __name__ == "__main__":
    sys.exit(main())
