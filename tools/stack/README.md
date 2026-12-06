# tools/stack: the largest stack frames of a firmware image

`frames.py` reads the `.stack_sizes` section LLVM writes with `-Z emit-stack-sizes` (pairs of function address and frame
size) from the **linked ELF** of the Xtensa target (the section survives the ESP-IDF link; checked on `esp` 1.98.1.0) and
names the functions with the symbol table (`rustfilt` when installed, else a legacy-scheme reader). A frame is one
function's own stack; a path's depth is the sum along it, which the field log's `k=stk` lines (the event and the view of a
new low) tell. Functions without a recorded frame (assembly, C) are absent.

    python3 -I tools/stack/frames.py ELF [--top N] [--min BYTES] [--first SUBSTR]... [--json] [--no-rustfilt]

It prints two lists: the frames whose name holds `nota_core::app` or `executor` (or your `--first` words), and the largest
overall. A build without the section exits 2 with the hint.

## The build (a cold build once, a rebuild about 2 minutes)

A separate target directory keeps the normal `target/` cache warm. `--config …rustflags` replaces the rustflags of
`.cargo/config.toml`, so the `espidf_time64` cfg is repeated. embuild takes the directory above the target dir for the
workspace root, so three links in `target/` (git-ignored) make `target/stack` find the IDF tools, the partition table and
the defaults (without them it downloads another 4.5 GB IDF into `target/.embuild`):

    cd target; ln -s ../.embuild .embuild; ln -s ../partitions.csv partitions.csv; ln -s ../sdkconfig.defaults sdkconfig.defaults; cd ..
    . ~/export-esp.sh
    cargo +esp build -p firmware --release --target xtensa-esp32s3-espidf -Zbuild-std=std,panic_abort --locked \
        --features fieldlog --target-dir target/stack \
        --config 'target.xtensa-esp32s3-espidf.rustflags=["--cfg","espidf_time64","-Zemit-stack-sizes","-Clink-arg=-Wl,-T,/tmp/stack.ld"]'
    python3 -I tools/stack/frames.py target/stack/xtensa-esp32s3-espidf/release/firmware

IDF 6 links with `--orphan-handling=error`, which refuses the `.stack_sizes` sections (`unplaced orphan section`): the extra
linker script `/tmp/stack.ld` gives them a place without loading them (`printf 'SECTIONS\n{\n  .stack_sizes 0 (INFO) : { *(.stack_sizes) }\n}\n' > /tmp/stack.ld`).
The first build with new rustflags rebuilds `std` too; later ones relink in minutes.

The toolchain's `objdump -d` prints the words of `.flash.text` as data, not instructions, so there is no static call
graph here: the deepest path comes from the frames of the functions the `k=stk` event names.
