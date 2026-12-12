#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    BreakingCase,
    ClaimFalse,
    AmbiguousSeed,
    NoSuchFunction,
    StagedBuild,
    NotPrepared,
    UnconnectedBranch,
    DefinedHere,
    SeedNotCalled,
    SameCase,
}

pub const ALL: &[Code] = &[
    Code::BreakingCase,
    Code::ClaimFalse,
    Code::AmbiguousSeed,
    Code::NoSuchFunction,
    Code::StagedBuild,
    Code::NotPrepared,
    Code::UnconnectedBranch,
    Code::DefinedHere,
    Code::SeedNotCalled,
    Code::SameCase,
];

impl Code {
    pub fn name(self) -> &'static str {
        match self {
            Code::BreakingCase => "E::Breaking_Case",
            Code::ClaimFalse => "E::Claim_False",
            Code::AmbiguousSeed => "E::Ambiguous_Seed",
            Code::NoSuchFunction => "E::No_Such_Function",
            Code::StagedBuild => "E::Staged_Build",
            Code::NotPrepared => "E::Not_Prepared",
            Code::UnconnectedBranch => "E::Unconnected_Branch",
            Code::DefinedHere => "E::Defined_Here",
            Code::SeedNotCalled => "E::Seed_Not_Called",
            Code::SameCase => "E::Same_Case",
        }
    }

    pub fn headline(self) -> &'static str {
        match self {
            Code::BreakingCase => "a breaking case is required",
            Code::ClaimFalse => "the claim came out false",
            Code::AmbiguousSeed => "a seed roots on one function",
            Code::NoSuchFunction => "a seed roots on a function that is here",
            Code::StagedBuild => "the tests did not build",
            Code::NotPrepared => "running .sapling/prepare failed",
            Code::UnconnectedBranch => "a branch goes through where its roots meet",
            Code::DefinedHere => "a test file defines nothing",
            Code::SeedNotCalled => "a check calls its seed's function",
            Code::SameCase => "a breaking case runs something its claim does not",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Code::BreakingCase => EXPLAIN_BREAKING_CASE,
            Code::ClaimFalse => EXPLAIN_CLAIM_FALSE,
            Code::AmbiguousSeed => EXPLAIN_AMBIGUOUS_SEED,
            Code::NoSuchFunction => EXPLAIN_NO_SUCH_FUNCTION,
            Code::StagedBuild => EXPLAIN_STAGED_BUILD,
            Code::NotPrepared => EXPLAIN_NOT_PREPARED,
            Code::UnconnectedBranch => EXPLAIN_UNCONNECTED_BRANCH,
            Code::DefinedHere => EXPLAIN_DEFINED_HERE,
            Code::SeedNotCalled => EXPLAIN_SEED_NOT_CALLED,
            Code::SameCase => EXPLAIN_SAME_CASE,
        }
    }

    pub fn named(what: &str) -> Result<Code, String> {
        ALL.iter().copied().find(|c| c.name() == what).ok_or_else(|| {
            format!("there is no `{what}`. The codes are:\n{}", listed())
        })
    }
}

pub fn explaining(verdict: &str) -> Option<Code> {
    match verdict {
        "rejected" => Some(Code::BreakingCase),
        "failed" => Some(Code::ClaimFalse),
        _ => None,
    }
}

pub fn listed() -> String {
    ALL.iter()
        .map(|c| format!("    {:<20} {}", c.name(), c.headline()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn refused(code: Code, said: &str, items: &[String]) -> String {
    let pointed = match items.is_empty() {
        true => String::new(),
        false => format!("\n\n{}", items.join("\n")),
    };
    format!(
        "{said} [Code#`{name}`] - See: sapling help -e {name} for more info.{pointed}",
        name = code.name()
    )
}

const EXPLAIN_BREAKING_CASE: &str = "\
A breaking case is required. A function which cannot break is not a function, because more than one
output can theoretically be produced for the same input.

Rather, really, it is the inverse that is true. You can't know if something could have multiple
states if you cannot show where the range begins and ends.

While it is not proof in and of itself, as an input's range can be infinite, and so can the output
range; what a breaking case shows is evidence that any one input gives one output. Many inputs can
have the same output. But they cannot have different outputs. The breaking case gives a strong piece
of evidence in showing that a function is a function because it can at least prove there is one
thing which it cannot give output for, and so as long as that never becomes a valid output, it
remains highly likely that it is still a valid function.

Summary: Remember, a function can have an infinite number of inputs produce the same output, but it
can NOT have more than one output for the same input. That is the actual definition of a function. A
breaking case is not absolutely conclusive proof, but it strongly supports the thesis of a function.
It is therefore a minimum requirement.
";

const EXPLAIN_AMBIGUOUS_SEED: &str = "\
A seed roots on one function. A name which answers to two functions is not a name, because the thing
it is supposed to point at was never decided.

Rather, really, it is the pointing that is the whole of it. A seed is not a label stuck on a pile of
code; it is the single place every test above it leans on, and a structure is only a blast cone
because there is exactly one thing at the bottom of it. Two candidates do not give a wider root, they
give no root, and every verdict grown on it would be a verdict about something nobody chose.

Sapling will not guess, and it will not take the first one it found. Guessing is the one failure the
whole system exists to prevent: a test that goes green because of something sapling picked, rather
than something the program did, is worse than no test at all, because it will be believed. So it
stops, names every function the path could have meant, and waits for a longer path that means one.

Summary: Remember, a seed is one function from the actual program, and exactly one. A name that
resolves to several has told you it is not specific enough yet, which is information and not an
obstacle. Say more of the path until it means one thing. It is therefore a minimum requirement.
";

const EXPLAIN_NO_SUCH_FUNCTION: &str = "\
A seed roots on a function that is here. A name which answers to nothing cannot be rooted on, because
there is no program behind it to be right or wrong about.

Rather, really, this is the same rule as the one above it, read from the other end. A seed must
resolve to exactly one function; two is too many and none is too few, and both of them fail for the
one reason, which is that the root was never established. A test is a claim about a program. Where
there is no program at that path, there is nothing the claim could be about.

Sapling reads the real sources before any test runs, so this is caught while you are still standing
at the terminal with the path in your hand. The usual causes
are ordinary: the path is spelt for a module that does not hold it, the function was renamed since,
or it is a method and the type it hangs from is missing from the front of the path.

Summary: Remember, a seed names a function in the program, and the program is the authority on which
functions there are. Not the `.b` file, not the test, and not the name you were expecting to work. It is
therefore a minimum requirement.
";

const EXPLAIN_STAGED_BUILD: &str = "\
The tests did not build. Source which does not compile has made no claim, because a claim has to run
before it can be true or false.

Rather, really, the build is the first test and it is one sapling did not have to write. Everything
the staged copy does to your code is answerable at compile time: each function a `.b` file calls is
reached by a wrapper that names it, the tests' Rust helpers are compiled into the crate they sit
beside, and each crate under test is built as a library to load. Any of those being wrong fails here,
loudly, rather than quietly changing what the run measured.

The compiler's own words follow, unedited. Sapling adds nothing to them and softens nothing, because
the error is about your program and rustc is better at saying so than a wrapper around it would be.
Where the fault is sapling's own transform rather than your source, it will name a file under the
staged copy rather than one in the project, and that is the tell.

Summary: Remember, a test that cannot be built has not been run, and a suite that cannot be built has
no result at all — not a failure, not a pass, nothing. Fix what the compiler names and run it again.
It is therefore a minimum requirement.
";

const EXPLAIN_CLAIM_FALSE: &str = "\
The claim came out false. Nothing is broken by this on its own, because a claim that can come out
false is the only kind worth writing down.

Rather, really, this is the system working rather than failing. The reason beside it is the one the
test gave itself, in its own words, and it is a fact about the program rather than about sapling. Two
things can be true here and only you can say which: the program is wrong, or the claim was. A test is
a theorem awaiting demonstration, and a demonstration that comes out the other way has demonstrated
something either way.

What it does mean is that everything leaning on this goes unasked. The answer above it is already
known, so sapling does not ask it, and those nodes take no verdict and appear only in the count of
what did not run. Its neighbours are untouched — a test beside this one, or on another chain, still
runs and still counts. One broken thing reads as one failure and a number, never as forty peers.

Summary: Remember, a failed claim is a result and not a fault in the test. It says the program and
the claim disagree, and it does NOT say which of them is wrong. Read the reason, decide which one
moved, and change that one. It is therefore information, not an obstacle.
";

const EXPLAIN_NOT_PREPARED: &str = "\
Running .sapling/prepare failed. A project that needs setting up before it will build has to do that
setting up itself, because sapling has no way to know what it involves and no business guessing.

Rather, really, the project already knows. A static library to provision, a toolchain to put on the
path, an environment to source, a nix shell to enter — whatever it is, there is a script or a command
that does it, and that command is the answer. Sapling asks for it once, in `.sapling/prepare`, and
then runs it and builds on top of what it left behind. It does not reimplement the setup, read the
script, or try to work out what the project meant.

What is carried across is the environment the command finished with, whole. That is what `source` is
for and what a shell hands back, so a prepare that exports a path, a flag or a prefix reaches the
build exactly as it would have reached a build you ran yourself. Nothing else crosses: the command
runs at the plot root and its output is not the point, only what it leaves set.

Summary: Remember, the project builds itself and sapling builds on top of it. A plot that will not
prepare has not been asked the right thing, or the thing it was asked has an error of its own. Read
what the command said, fix that, and run it again. It is therefore the project's answer and not
sapling's.
";

const EXPLAIN_UNCONNECTED_BRANCH: &str = "\
A branch goes through where its roots meet. A branch that names two tests and never touches the place
they connect has proved nothing about how they connect, because naming a thing is not using it.

Rather, really, that is the whole point of a branch. Every test roots in a function of the program: a
seed in the one it is planted on, or in whatever the test under it roots in. Two of those roots
meet somewhere in the program, in a function that calls into both of them, and that function is what
the branch is about. So the branch has to call it, and so does every one of its breaking cases, which
shows that the function both roots feed into can come out true for the claim and false for each
break. A branch that calls something else entirely is a test that proves nothing, wearing the names
of two that did.

Sapling reads the calls out of the source. It finds each item's root, finds every function in the
program that reaches all of them, and refuses the branch when its claim or one of its breaking cases
calls none of those. It lists where they do meet, so the function to call is never a guess. Joining
two things that root in the same function is refused too, since there is nothing between them to
connect.

Summary: Remember, a branch is a claim about where two functions of the program meet, and it has to
go there to make it. Call the function they both feed into, from the claim and from every breaking
case. It is therefore a minimum requirement.
";

const EXPLAIN_DEFINED_HERE: &str = "\
A test file defines nothing. A function written in the test is a second program standing beside
the first, and a claim made through it is a claim about the stand-in.

Rather, really, it is the stand-in that gets tested. A helper that builds the arguments, calls
something, and turns the answer into text decides what reaches the program and what comes back from
it, and nothing checks the helper. When it is wrong, both halves of the pair are wrong together, and
they still disagree with each other, so the test passes. It looks like a claim about the program and
it is a claim about code that exists only in the test file.

So a `.b` file holds seeds, branches, checks and the `let` lines that derive their inputs, and
nothing else: no code block, and no `fn`, `impl`, `trait`, `struct`, `enum`, `type`, `mod` or
`macro_rules!`. Inputs are made by calling the program
and Cordial's builtins, the same way the program's own callers make them.

Summary: Remember, a test calls the program as it is. If a check cannot reach the function without
help written for it, the function is out of the test's reach, and that is what to fix. It is
therefore a minimum requirement.
";

const EXPLAIN_SEED_NOT_CALLED: &str = "\
A check calls its seed's function. A seed names the function it is a test of, and a check that never
calls that function has only borrowed the name.

Rather, really, the name is the claim. `seed parse` says that what follows is true or false because
of `parse`, and a check that calls something else can come out either way for reasons that have
nothing to do with it. Every structure grown on that seed then leans on a root that was never asked.

Sapling reads each `make` and `break` and finds the seed's alias called in it, as a function or as a
method. Lines before a check may call anything to build its inputs; the check itself calls the
function. In a branch, each breaking case calls the function its alias names, and the claim calls
where they meet.

Summary: Remember, a check is the seed's function being called, with the answer compared. If the
function is not in the check, the check is about something else. It is therefore a minimum
requirement.
";

const EXPLAIN_SAME_CASE: &str = "\
A breaking case runs something its claim does not. Running the same call twice and expecting two
different answers shows nothing, because the second can only fail by the expectation being changed.

Rather, really, that pair has a single case in it. A breaking case is the neighbouring input under
which the program gives a different answer, and it is the program that has to do the disagreeing.
When the call is the same and only the `when` moved, the break comes out false whatever the program
does, so it can never catch anything, and it stands beside its claim as a theorem with no boundary.

So the `break` runs an expression different from its `make`, or the lines between them change what
the expression sees.

Summary: Remember, a breaking case changes the input and keeps the claim. Changing the claim and
keeping the input is the same test with a guaranteed failure stapled to it. It is therefore a
minimum requirement.
";
