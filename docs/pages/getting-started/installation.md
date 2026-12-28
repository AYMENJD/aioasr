---
description: Install aioasr with pip on Linux, macOS or Windows, and check that it works.
---

# Installation

You need Python {{ python }} or newer. One command installs everything:

```bash
{{ install }}
```

Check it:

```bash
python -c "import aioasr; print(aioasr.ENGINE_VERSION, aioasr.KERNELS)"
```

This prints the version of the engine and the code it picked for your processor.

aioasr has no other Python packages behind it. There is no PyTorch, no CUDA and no separate program to install.

## Supported systems

| System | Processors |
| --- | --- |
| Linux with glibc 2.17 or newer, such as Ubuntu, Debian and Fedora | x86-64, ARM64 |
| Alpine Linux | x86-64, ARM64 |
| Windows 10 and 11 | x86-64, ARM64 |
| macOS 11 or newer | Apple silicon, Intel |

Any x86-64 processor works. Newer ones are faster, and [Performance](../guides/performance.md) shows how much.

On other systems pip builds the package from source. This needs [Rust](https://rustup.rs) and takes a few minutes.

## Models

The package has no speech models inside. The first time you use a language, its model is downloaded from Hugging Face, between 30 and 40 MB, and kept in your cache folder.

[Models](../guides/models.md) shows where that is, how to change it, and how to prepare a machine without a network.

## From source

To work on the library itself, install Rust and run this in a clone of the [repository](https://github.com/AYMENJD/aioasr):

```bash
pip install maturin
maturin develop --release
```

Do not forget `--release`. Without it the engine is many times slower.
