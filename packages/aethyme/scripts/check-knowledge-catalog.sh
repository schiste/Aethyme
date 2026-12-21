#!/bin/bash
# Keep the stable operator entry point. The validator reads each source only once.
set -euo pipefail
exec python3 -I -B "$(dirname "$0")/knowledge_catalog.py"
