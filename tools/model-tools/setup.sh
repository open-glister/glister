#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 AnnoyingTechnology
#
# Installs the Python tools that make and measure smaller models (issue #80)
# into target/model-tools, at the versions of requirements.txt. Needs `uv`,
# and downloads from PyPI.
set -eu
cd "$(dirname "$0")/../.."
uv venv --python 3.12 target/model-tools
uv pip install --python target/model-tools/bin/python -r tools/model-tools/requirements.txt
