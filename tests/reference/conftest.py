"""The harness package lives next to the tests; 0.X modules are imported only inside capture processes."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
