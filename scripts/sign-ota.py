#!/usr/bin/env python3
"""Thin alias: sign a firmware image into MOTA format. See scripts/ota-usb."""

from __future__ import annotations

import runpy
import sys
from pathlib import Path

if __name__ == "__main__":
    script = Path(__file__).with_name("ota-usb")
    sys.argv = [str(script), "sign", *sys.argv[1:]]
    runpy.run_path(str(script), run_name="__main__")
