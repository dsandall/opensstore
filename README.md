# opensstore

The default FPGA toolchain of [shortshift](https://shortshift.doubularity.dev): an open
Yosys + nextpnr-xilinx flow for Xilinx 7-series parts that builds a design in pieces and
reuses the pieces it has already built.

You don't install this repo by hand. `shortshift install opensstore` pulls its Docker image,
and `shortshift build` drives it. See the [shortshift guides](https://shortshift.doubularity.dev/guides/setup.html).

## What's here

| Path | What |
|---|---|
| `split_flow/` | The split flow: `sstore` (Rust), the content-addressed build store and its Python hooks |
| `split_flow/opensstore-contract/` | The options and attestation protocol shortshift talks to |
| `nextpnr-xilinx` | Submodule: opensstore's fork of openXC7's nextpnr-xilinx |
| `nextpnr-himbaechel/` | The openXC7/nextpnr build recipe and opensstore's patches to it |
| `yosys-patches/` | Patches to Yosys |
| `Dockerfile`, `Dockerfile.himbaechel`, `release/` | The toolchain images and their identity stamp |
| `scripts/` | Build the toolchain from source (`dev-install.sh`, which `shortshift install opensstore-src` runs) |
| `examples/`, `tests/` | Example designs and test corpora |

## Develop

```sh
cargo test                                   # sstore
uv run --with pytest pytest split_flow/tests
```

## License

opensstore's own code is MIT ([LICENSE](LICENSE)). The patches to nextpnr
(`nextpnr-himbaechel/`) and Yosys (`yosys-patches/`) are ISC, like the projects they patch,
so they can go upstream; `nextpnr-himbaechel/recipe/` is a copy of shortshift's openXC7
recipe and keeps its terms. The `nextpnr-xilinx` submodule is ISC under its own `COPYING`.
The Docker images contain third-party software under its own licenses; shortshift's
`THIRD_PARTY.md` lists them.
