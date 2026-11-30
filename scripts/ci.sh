#!/bin/sh
# Runs the checks of .github/workflows/rust.yml.
# The environment setup (toolchain, targets, cargo tools) is not done here.
set -eux

export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-nightly-2026-11-09}"

cargo fmt --check

for bsp in aarch64_virt raspi5 raspi4 raspi3; do
    make check_aarch64 BSP="$bsp"
done
make check_x86_64
make check_riscv32
make check_riscv64
make check_std
make check_armv8m

for t in aarch64_virt raspi raspi5 x86 rv32 rv64 std rd_gen_to_dags; do
    cargo "clippy_$t" -- --deny warnings
done

AWKERNEL_NUM_MAX_CPU=1 cargo clippy_armv8m -- --deny warnings
AWKERNEL_NUM_MAX_CPU=1 RUSTFLAGS="-C panic=unwind" cargo clippy_armv8m -- --deny warnings

# Without preemption.
cargo clippy_x86 --features no_preempt -- --deny warnings
cargo clippy_aarch64_virt --features no_preempt -- --deny warnings
AWKERNEL_NUM_MAX_CPU=1 cargo clippy_armv8m --features no_preempt -- --deny warnings

make udeps

RUSTFLAGS="-D warnings" make test

# Per-CPU arrays are sized by NUM_MAX_CPU at compile time.
AWKERNEL_NUM_MAX_CPU=1 RUSTFLAGS="-D warnings" cargo test_awkernel_lib
AWKERNEL_NUM_MAX_CPU=1 RUSTFLAGS="-D warnings" cargo test_awkernel_async_lib
