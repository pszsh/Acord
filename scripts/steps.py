import collections
import difflib
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, subprocess.run(["xcrun", "lldb", "-P"], capture_output=True, text=True, check=True).stdout.strip())
import lldb

MOST_CALLS = 40
STEPS_A_SIDE = 40000
STARTING_CALL = 1000
CALLS = 10**11
RUNNING_SECONDS = 4.0
SIDES = ("rust", "cordial")
SAMPLES = 1000
SAMPLE_GAP = 0.001
HOT_REGIONS = 6
REGION_GAP = 64
KINDS = [
    ("call", ("bl", "blr", "blraa", "blrab")),
    ("return", ("ret", "retab", "retaa")),
    ("load", ("ldr", "ldp", "ldur", "ldrb", "ldrh", "ldrsb", "ldrsh", "ldrsw", "ldurb", "ldurh", "ldursw", "ldursb", "ldursh")),
    ("store", ("str", "stp", "stur", "strb", "strh", "sturb", "sturh")),
    ("compare", ("cmp", "cmn", "tst", "ccmp", "ccmn", "fcmp")),
    ("multiply", ("mul", "madd", "msub", "smulh", "umulh", "smull", "umull", "smaddl", "umaddl", "mneg")),
    ("divide", ("sdiv", "udiv")),
    ("move", ("mov", "movz", "movk", "movn", "fmov")),
    ("select", ("csel", "cset", "csinc", "cinc", "csneg", "cneg", "csetm", "csinv", "fcsel")),
]
STORE_WIDTH = {"strb": 8, "sturb": 8, "strh": 16, "sturh": 16}
STACK_BASES = ("sp", "x29", "fp")


def kind_of(mnemonic):
    if mnemonic in ("b", "br", "cbz", "cbnz", "tbz", "tbnz") or mnemonic.startswith("b."):
        return "branch"
    for kind, names in KINDS:
        if mnemonic in names:
            return kind
    return "arithmetic"


def stored(frame, mnemonic, operands):
    if kind_of(mnemonic) != "store":
        return []
    before, _, address = operands.partition("[")
    if address.split(",")[0].strip().rstrip("]") in STACK_BASES:
        return []
    width = STORE_WIDTH.get(mnemonic, 64)
    values = []
    for reg in [r.strip() for r in before.split(",") if r.strip()]:
        if reg in ("xzr", "wzr"):
            values.append(0)
            continue
        if reg[0] not in "xw":
            return []
        value = frame.FindRegister("x" + reg[1:]).GetValueAsUnsigned()
        values.append(value & ((1 << min(width, 32 if reg[0] == "w" else 64)) - 1))
    return values


def latch_in(frame, mnemonic, operands):
    if mnemonic != "cmp":
        return False
    registers = [r.strip() for r in operands.split(",")]
    return any(r[:1] == "x" and frame.FindRegister(r).GetValueAsUnsigned() == CALLS for r in registers)


def settled(listener, wanted):
    event = lldb.SBEvent()
    deadline = time.time() + 60
    while time.time() < deadline:
        if listener.WaitForEvent(1, event) and lldb.SBProcess.EventIsProcessEvent(event):
            if lldb.SBProcess.GetStateFromEvent(event) == wanted:
                return
    sys.exit(f"the run never reached {lldb.SBDebugger.StateAsCString(wanted)}")


def counter_at(frame):
    raw = frame.GetThread().GetProcess().ReadMemory(frame.GetPC(), 4, lldb.SBError())
    instruction = frame.GetThread().GetProcess().GetTarget().GetInstructions(lldb.SBAddress(frame.GetPC(), frame.GetThread().GetProcess().GetTarget()), raw)[0]
    registers = [r.strip() for r in instruction.GetOperands(frame.GetThread().GetProcess().GetTarget()).split(",")]
    values = [frame.FindRegister(r).GetValueAsUnsigned() for r in registers if r[:1] == "x"]
    return next(v for v in values if v != CALLS)


def window(steps, program, side, length, latch=None, skip=STARTING_CALL):
    debugger = lldb.SBDebugger.Create()
    debugger.SetAsync(latch is None)
    target = debugger.CreateTarget(steps)
    target.BreakpointCreateByName("steps_begin")
    error = lldb.SBError()
    listener = debugger.GetListener()
    process = target.Launch(listener, ["run", program, side, str(CALLS)], None, None, None, None, ".", lldb.eLaunchFlagDisableASLR, False, error)
    if latch is None:
        settled(listener, lldb.eStateStopped)
        target.DeleteAllBreakpoints()
        process.Continue()
        settled(listener, lldb.eStateRunning)
        time.sleep(RUNNING_SECONDS)
        process.Stop()
        settled(listener, lldb.eStateStopped)
        debugger.SetAsync(False)
    else:
        target.DeleteAllBreakpoints()
        debugger.HandleCommand(f"breakpoint set --hardware --address {latch:#x} --ignore-count {skip}")
        process.Continue()
        target.DisableAllBreakpoints()
    thread = process.GetThreadAtIndex(0)
    start = counter_at(thread.GetFrameAtIndex(0)) if latch is not None else None
    print(f"{side}: stepping from 0x{thread.GetFrameAtIndex(0).GetPC():x}, {lldb.SBDebugger.StateAsCString(process.GetState())}, {process.GetNumThreads()} threads", file=sys.stderr)
    known = {}
    trace = []
    found = None
    for _ in range(int(length)):
        thread = process.GetSelectedThread()
        frame = thread.GetFrameAtIndex(0)
        pc = frame.GetPC()
        if pc not in known:
            address = lldb.SBAddress(pc, target)
            raw = process.ReadMemory(pc, 4, error)
            if raw is None:
                for last, _ in trace[-6:]:
                    print(f"  0x{last:x}  {known[last][0]} {known[last][1]}  [{known[last][2]}]", file=sys.stderr)
                sys.exit(f"{side}: could not read the instruction at 0x{pc:x} after {len(trace)} steps: {error}, {lldb.SBDebugger.StateAsCString(process.GetState())}")
            instruction = target.GetInstructions(address, raw)[0]
            symbol = address.GetSymbol()
            owner = symbol.GetName() if symbol.IsValid() and symbol.GetName() else "compiled code"
            known[pc] = (instruction.GetMnemonic(target), instruction.GetOperands(target), owner)
        mnemonic, operands, _ = known[pc]
        if latch is None and latch_in(frame, mnemonic, operands):
            found = pc
            break
        trace.append((pc, stored(frame, mnemonic, operands)))
        thread.StepInstruction(False)
    process.Kill()
    return known, trace, found if latch is None else start


def listing(known, counts, calls, title):
    print(f"\n-- {title}")
    for pc, n in sorted(counts.items()):
        mnemonic, operands, owner = known[pc]
        print(f"  {n / calls:7.2f}  0x{pc:x}  {mnemonic} {operands}  [{owner}]")


def profile(side, known, trace, calls):
    counts = collections.Counter(pc for pc, _ in trace)
    kinds = collections.Counter()
    owners = collections.Counter()
    for pc, n in counts.items():
        mnemonic, _, owner = known[pc]
        kinds[kind_of(mnemonic)] += n
        owners[owner] += n
    print(f"\n== {side}: {len(trace) / calls:.1f} instructions a call in the window")
    print("by kind:  " + ", ".join(f"{kind} {n / calls:.1f}" for kind, n in kinds.most_common()))
    for owner, n in owners.most_common():
        print(f"  {n / calls:9.1f}  {owner}")
    listing(known, counts, calls, f"{side}, every instruction, a call")


def anchors(trace):
    keys, places = [], []
    for at, (_, values) in enumerate(trace):
        for value in values:
            keys.append(value & 0xFFFF)
            places.append(at)
    return keys, places


def text_at(known, trace, at):
    mnemonic, operands, _ = known[trace[at][0]]
    return f"{mnemonic} {operands}"


def compared(rust, cordial, calls):
    (rust_known, rust_trace), (our_known, our_trace) = rust, cordial
    rust_keys, rust_places = anchors(rust_trace)
    our_keys, our_places = anchors(our_trace)
    matcher = difflib.SequenceMatcher(None, rust_keys, our_keys, autojunk=False)
    pairs = [(rust_places[a + k], our_places[b + k]) for a, b, size in matcher.get_matching_blocks() for k in range(size)]
    print(f"\n== stores lined up: {len(pairs)} of {len(rust_keys)} (rust) and {len(our_keys)} (cordial) stored values")
    print("\nthe gap, one call: where each side writes the same value, in instructions since the window began")
    print(f"  {'rust':>7} {'cordial':>8} {'gap':>6} {'grew':>5}  rust store / cordial store")
    for (ra, oa), (rb, ob) in zip(pairs, pairs[1:]):
        if rb > rust_places[0] + len(rust_trace) / calls * 2:
            break
        print(f"  {rb:7d} {ob:8d} {ob - rb:6d} {(ob - oa) - (rb - ra):5d}  {text_at(rust_known, rust_trace, rb)} / {text_at(our_known, our_trace, ob)}")
    stretches = collections.defaultdict(lambda: [0, 0, 0, collections.Counter()])
    for (ra, oa), (rb, ob) in zip(pairs, pairs[1:]):
        stretch = stretches[(our_trace[oa][0], our_trace[ob][0])]
        stretch[0] += rb - ra
        stretch[1] += ob - oa
        stretch[2] += 1
        stretch[3].update(pc for pc, _ in our_trace[oa:ob])
    worst = sorted(stretches.items(), key=lambda item: item[1][0] - item[1][1])
    print("\nstretches between matching stores, where the gap grows most first (instructions a call: rust, cordial):")
    for (start, end), (rust_cost, our_cost, seen, pcs) in worst[:8]:
        print(f"\n  rust {rust_cost / calls:7.1f}   cordial {our_cost / calls:7.1f}   from 0x{start:x} to 0x{end:x}, {seen} times")
        listing(our_known, pcs, calls, "cordial in this stretch")


def sampled(steps, program, side):
    debugger = lldb.SBDebugger.Create()
    debugger.SetAsync(True)
    target = debugger.CreateTarget(steps)
    target.BreakpointCreateByName("steps_begin")
    error = lldb.SBError()
    listener = debugger.GetListener()
    process = target.Launch(listener, ["run", program, side, str(CALLS)], None, None, None, None, ".", lldb.eLaunchFlagDisableASLR, False, error)
    settled(listener, lldb.eStateStopped)
    target.DeleteAllBreakpoints()
    pcs = collections.Counter()
    for _ in range(SAMPLES):
        process.Continue()
        settled(listener, lldb.eStateRunning)
        time.sleep(SAMPLE_GAP)
        process.Stop()
        settled(listener, lldb.eStateStopped)
        pcs[process.GetThreadAtIndex(0).GetFrameAtIndex(0).GetPC()] += 1
    regions = []
    for pc in sorted(pcs):
        if regions and pc - regions[-1][-1] <= REGION_GAP:
            regions[-1].append(pc)
        else:
            regions.append([pc])
    regions.sort(key=lambda region: -sum(pcs[pc] for pc in region))
    print(f"\n== {side}: {SAMPLES} samples")
    for region in regions[:HOT_REGIONS]:
        start, end = region[0], region[-1] + 4
        share = sum(pcs[pc] for pc in region) / SAMPLES
        raw = process.ReadMemory(start, end - start, error)
        symbol = lldb.SBAddress(start, target).GetSymbol()
        owner = symbol.GetName() if symbol.IsValid() and symbol.GetName() else "compiled code"
        print(f"\n-- {share:6.1%} of samples, 0x{start:x} to 0x{end:x} [{owner}]")
        for instruction in target.GetInstructions(lldb.SBAddress(start, target), raw):
            at = instruction.GetAddress().GetLoadAddress(target)
            print(f"  {pcs[at]:5d}  0x{at:x}  {instruction.GetMnemonic(target)} {instruction.GetOperands(target)}")
    process.Kill()


def main():
    if len(sys.argv) not in (3, 4) or sys.argv[3:] not in ([], ["sample"]):
        sys.exit("steps.py <steps binary> <program> [sample]")
    program = sys.argv[2]
    steps = f"/tmp/acord/steps-{os.getpid()}"
    shutil.copy2(sys.argv[1], steps)
    try:
        if sys.argv[3:] == ["sample"]:
            for side in SIDES:
                sampled(steps, program, side)
        else:
            lockstep(steps, program)
    finally:
        os.remove(steps)


def lockstep(steps, program):
    costs = dict(zip(SIDES, map(float, subprocess.run([steps, "count", program], capture_output=True, text=True, check=True).stdout.split())))
    print(f"instructions a call: rust {costs['rust']:.1f}, cordial {costs['cordial']:.1f}")
    calls = max(1, min(MOST_CALLS, int(STEPS_A_SIDE // max(costs.values()))))
    traced = {}
    starting = STARTING_CALL
    for side in ("cordial", "rust"):
        _, _, latch = window(steps, program, side, calls * costs[side])
        if latch is None:
            sys.exit(f"no compare against the count of calls in {side}'s window")
        skip = STARTING_CALL if side == "cordial" else starting
        known, trace, start = window(steps, program, side, calls * costs[side], latch, skip)
        if side == "cordial":
            starting = start
        elif start != starting:
            skip = max(skip + starting - start, 0)
            known, trace, start = window(steps, program, side, calls * costs[side], latch, skip)
        traced[side] = (known, trace)
        print(f"{side}: the loop's latch is at 0x{latch:x}; stepped from the latch counting {start}", file=sys.stderr)
    for side in SIDES:
        profile(side, *traced[side], calls)
    compared(traced["rust"], traced["cordial"], calls)


if __name__ == "__main__":
    main()
