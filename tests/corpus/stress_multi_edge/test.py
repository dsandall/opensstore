#!/usr/bin/env python3
import sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent.parent))
from mega_tester import main
from stress_test import test
if __name__ == "__main__":
    main(test)
