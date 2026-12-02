"""Relay worker tests package.

Present so ``from tests.helpers import ...`` resolves under pytest
(conftest.py puts relay/ on sys.path). The Python worker's stdlib
harness loaded helpers by file path and never needed it; pytest
does.
"""
