#!/usr/bin/env python3
"""Convert a raw binary to Verilog hex .mem format (one 32-bit word per line)."""
import sys

in_path, out_path = sys.argv[1], sys.argv[2]
data = open(in_path, 'rb').read()
pad = (4 - len(data) % 4) % 4
data += b'\x00' * pad

lines: list[str] = []
for i in range(0, len(data), 4):
    w = int.from_bytes(data[i:i+4], 'little')
    lines.append(f'{w:08x}')

open(out_path, 'w').write('\n'.join(lines) + '\n')
print(f'Generated {len(lines)} words -> {out_path}')
