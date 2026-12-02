"""pytest configuration for the Relay worker tests.

Inserts the relay/ directory on sys.path so ``molecule_relay`` is
importable without an install (the worker is run from its own
directory in the Docker image; there is no installed package yet).
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
