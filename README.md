# Acord

A native markdown editor with a compiler built in.

![A note about a guitar pickup, with its tests beside it](https://img.else-if.org/i/Acord-Showcases/Examples/Example3.png)

- Lines starting with `/=` evaluate. The result is printed inline below it.
- Tables are real, editable, and can carry formulas.
- Code in a note can be Cordial or Rust, and both are compiled.
- Functions can have tests. They run by themselves on every save, and show up beside the note.
- Runs on Rust + iced + wgpu, on macOS, Windows and Linux.

## Quickstart

Download it from [Releases](../../../releases). There's one for Windows, macOS and Linux, and you don't have to build anything.

- `acord` is the editor. This is all you need if you just want to write.
- `cordial` is the compiler. Notes need it to show results.
- `spore` builds projects with it.

Or build it from source.

### Building

Acord is written in Cordial, so you need [Spore](https://git.else-if.org/jess/spore) and the [Cordial](https://git.else-if.org/jess/cordial) compiler to build it. `cargo spore-init` downloads both for your platform and installs them:

```bash
git clone https://git.else-if.org/jess/Acord.git
cd Acord
cargo spore-init
spore install
```

You only need to run `spore-init` once. After that, just use `spore`. `spore install` builds and installs Acord.

If there isn't a Spore for your platform yet, or you want to build the whole thing from nothing, there's `cargo xtask bootstrap`.

`bootstrap` is the chain build that makes a Spore binary on any OS. It starts from the version cargo can build, uses that Spore to build the next one, and so on until the current version can be built. It only builds the versions it needs to get there, not every commit. At the end, Spore, Cordial and Acord are installed.

You need:

- git
- [rustup](https://rustup.rs)
- Python 3, for `bootstrap`
- On macOS, the Xcode command line tools
- On Linux, a C compiler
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

<img src="https://img.else-if.org/i/Acord-Showcases/Examples/Scratch.png" alt="A note with units, Project Euler problem 1 and a table" width="560">

The dim `fn main() {` is Acord's. Your code has to go in a `main` to run, so it writes one for you and shows it, since that's the real program.

### Math

```cordial
let m = 100
let v = 9.8
/= 0.5 * m * v^2   // 4802.000000000001
```

### Units

```cordial
enable spice

/= 4.7kR + 300R                           // 5kΩ
/= 1 / (6.2832 * (2.5H * 470pF).sqrt())   // 4.643016026798273kHz
/= 3 apples + 4 apples                    // 7 apples
```

### Take any function and invert it on a chosen variable in one line:

```cordial
fn L(f, c) {
    1 / ((2 * 3.14159 * f)^2 * c)
}

/= L(1000, 22e-9)    // 1.1513790319004527

let f0 = solve!(f, L)

/= f0(1.15, 22e-9)   // 1000.5993994473047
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

/= long   // [Notes { name: "taxes", pages: 12 }]
```

### The same thing in Cordial:

```cordial
let notes = [("groceries", 1), ("taxes", 12)]

for (name, pages) in notes {
    if pages > 10 {
        /= name   // taxes
    }
}
```

### Pack bits into a number

```cordial
#[derive(Debug)]
shape Row: u32 {
    { kind: u2 = 0, gain: i6, level: u24 }
    { kind: u2 = 1, left: u15, right: u15 }
}

let row: u32 = 0xc814
/= Row::try_from(row)   // Ok(Row { kind: 0, gain: 5, level: 200 })
```

### Tables

Tables work the way you'd expect from Numbers or Excel: cells, formulas, ranges, references between tables. Headings carry scope, so a table under `### Budget` becomes `@Budget` from anywhere in the document.

## Sapling

Tests go in a `.b` file next to the code, `pickup.md` -> `pickup.b`.

A seed tests one function. It has a `make`, which has to come out true, and a `break`, which has to come out false:

```cordial
seed impedance as ohms {
    make ohms(8e3, 2.5, 470e-12, 1000)[0].map(f64::round) when [8792, 16254]
    break ohms(8e3, 2.5, 470e-12, 2000)[0].map(f64::round) when [8792, 16254]
}
```

A branch tests functions together, and it only runs if their seeds passed. This one says a pickup resists the note it rings at more than it resists a lower one:

```cordial
branch [resonance, impedance] as [rings, ohms] {
    make ringing(8e3, 2.5, 470e-12) > size(ohms(8e3, 2.5, 470e-12, rings(2.5, 940e-12)))
    break ringing(8e3, 2.5, 470e-12) > size(ohms(8e3, 2.5, 470e-12, rings(2.5, 470e-12)))
}
```

Here's an example of a properly written set of functions in Cordial, with most of the types left out. Sapling validates each one on its own, and then the branch tests more than one of them together, to prove something about both of them at once.

![Every seed and the branch passing](https://img.else-if.org/i/Acord-Showcases/Examples/Example1.png)

Now here's where it finds right away that you've lost your broken case. `impedance` has `let hz = 1000` in it, so the `break` gives the same answer as the `make`. The seed gets rejected, and the branch doesn't run.

![The impedance seed rejected and the branch not run](https://img.else-if.org/i/Acord-Showcases/Examples/Example2.png)

And here is where `make`, `break` and branches really prove their worth. `impedance` remembers the last `hz` it was given, so every call changes the answer of the next one. The first call is right, so the `make` passes. The second one is wrong, but it's still a different number, so the `break` passes too.

![Every seed passing and the branch failing](https://img.else-if.org/i/Acord-Showcases/Examples/Example3.png)

This isn't anything special. We use mutexes all the time for all sorts of valid reasons, but they can end up hiding recursion where you aren't expecting it, and normally that's where you would miss something like this. In fact, I didn't plan this case. I accidentally found it when I was trying to write the second example, and realized how perfectly it showed exactly what this is all about.

Even though everything up until the branch was able to pass, the branch itself failed, as it should have. That's the purpose of having one, and of making tests this way instead of doing it traditionally.

It's still not perfect. If `impedance` stopped at 5000 `hz` instead, everything would pass, because none of the tests go that high. A test is only evidence. It can't prove a function is right, it can only show a small slice of it.

I may be foreshadowing a bit... I'm pretty sure. I am me after all, so, it's a fair guess on my part. 

Enjoy! Happy New Years!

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
    0.9.1 Binaries for Windows, macOS and Linux, and `cargo spore-init`. Units, shapes, any width integers, and tests that run in the editor.
    0.9.0 New compiler. Acord, Spore and Cordial can all be built from nothing with `bootstrap`.
    0.2.0 All platforms are fully supported. There's also been quite a bit of polish since 0.1.0.
    0.1.0 First Beta release. Primarily MacOS supported.

If you come across a platform specific bug, please let me know.
