# Acord

A native markdown editor with a compiler built in.

- Lines starting with `/=` evaluate. The result is printed inline below it.
- Tables are real, editable, and can carry formulas.
- Code in a note can be Cordial or Rust, and both are compiled.
- Runs on Rust + iced + wgpu, on macOS, Windows and Linux.

## Quickstart

Download a pre-compiled binary from [Releases](../../../releases). For 0.9.0 there's only one for macOS (Apple Silicon) so far. Windows and Linux are next.

Or build it from source.

### Building

Acord is written in Cordial, so you need [Spore](https://git.else-if.org/jess/spore) and the [Cordial](https://git.else-if.org/jess/cordial) compiler to build it. Spore is built with Spore, so if you don't have one yet, start with `bootstrap`:

```bash
git clone https://git.else-if.org/jess/Acord.git
cd Acord
cargo xtask bootstrap
```

`bootstrap` is the chain build that makes a Spore binary on any OS. It starts from the version cargo can build, uses that Spore to build the next one, and so on until the current version can be built. It only builds the versions it needs to get there, not every commit. At the end, Spore, Cordial and Acord are installed.

You only need to run `bootstrap` once. After that, just use `spore`. `spore install` builds and installs Acord.

You need:

- git
- [rustup](https://rustup.rs)
- Python 3
- On macOS, the Xcode command line tools
- On Windows, Visual Studio with the C++ tools and the Windows SDK

Where `spore install` puts it:

| OS | Path |
| --- | ---- |
| macOS | `/Applications/Acord.app` |
| Linux | `~/.local/bin/Acord`, with an entry in your app menu |
| Windows | `%LOCALAPPDATA%\Programs\Acord`, with a Start menu shortcut |

Other commands:

```bash
spore xtask build                     # release build only
spore xtask debug                     # debug build, foreground launch
cargo xtask bootstrap --toolchain=1   # build Spore and Cordial without installing them
```

On Linux, both x11 and wayland backends are linked into the binary by default.
Force one with `ACORD_FEATURES=wayland spore xtask build`

## What you can do here

### Math

```cordial
let m = 100
let v = 9.8
/= 0.5 * m * v^2
```

### Take any function and invert it on a chosen variable in one line:

```cordial
fn L(f, c) {
    1 / ((2 * 3.14159 * f)^2 * c)
}

/= L(1000, 22e-9)

let f0 = solve!(f, L)

/= f0(1.15, 22e-9)
```

### Rust in notes that compile:

```cordial
#[derive(Debug)]
struct Notes {
    name: String,
    pages: u32,
}

let notes = [
    Notes { name: "groceries".to_string(), pages: 1 },
    Notes { name: "taxes".to_string(), pages: 12 },
]

let long: Vec<_> = notes.iter().filter(|note| note.pages > 10).collect()

/= long
```

### The same thing in Cordial:

```cordial
let notes = [("groceries", 1), ("taxes", 12)]

for (name, pages) in notes {
    if pages > 10 {
        /= name
    }
}
```

Tables work the way you'd expect from Numbers or Excel: cells, formulas, ranges, references between tables. Headings carry scope, so a table under `### Budget` becomes `@Budget` from anywhere in the document.

## Spore and Cordial

I took the entire cargo and rustc sources, renamed them to spore and cordial, and wrote Cordial directly into the compiler as a new edition.

I kept Rust too. It can compile both, and they can use each other's modules within the same crate, and each other's crates too, with no boundaries or ABI layers required.

`.a` files are Cordial and `.rs` files are Rust. Everything you know about cargo works the same with `spore`.

## Where to start

- **Install** [Install](../../../wiki/Install) → [First Note](../../../wiki/First-Note)
- **Cordial Language** [Cordial Quickstart](../../../wiki/Cordial-Quickstart) → [Cordial Reference](../../../wiki/Cordial-Reference)
  - [Tables and formulas](../../../wiki/Cordial-Tables)
  - [solve! for inverting functions](../../../wiki/Cordial-solve)

A lot of the wiki is from before the new compiler, so parts of it are out of date.

## Status
    0.9.0 New compiler. Acord, Spore and Cordial can all be built from nothing with `bootstrap`.
    0.2.0 All platforms are fully supported. There's also been quite a bit of polish since 0.1.0.
    0.1.0 First Beta release. Primarily MacOS supported.

If you come across a platform specific bug, please let me know.
