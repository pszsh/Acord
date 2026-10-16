import io
import runpy
import sys
import time


def run_once(script, size):
    captured = io.BytesIO()
    text = io.TextIOWrapper(captured, encoding="utf-8", write_through=True)
    saved_stdout, saved_argv = sys.stdout, sys.argv
    sys.stdout = text
    sys.argv = [script, size]
    try:
        runpy.run_path(script, run_name="__main__")
    finally:
        sys.stdout = saved_stdout
        sys.argv = saved_argv
    text.flush()
    text.detach()
    return captured.getvalue()


def timed(script, size, times):
    at = time.perf_counter()
    outputs = [run_once(script, size) for _ in range(times)]
    return (time.perf_counter() - at) * 1000.0, outputs


def main():
    script, size, budget, written = sys.argv[1], sys.argv[2], float(sys.argv[3]), sys.argv[4]
    once = float("inf")
    twice = float("inf")
    samples = 0
    output = None
    started = time.perf_counter()
    while samples < 5 or time.perf_counter() - started < budget:
        one, first = timed(script, size, 1)
        two, both = timed(script, size, 2)
        if both[0] != first[0] or both[1] != first[0]:
            raise SystemExit(f"{script} printed one thing run once and another run twice")
        once = min(once, one)
        twice = min(twice, two)
        output = first[0]
        samples += 1
        if samples >= 200:
            break
    with open(written, "wb") as out:
        out.write(output)
    print(f"{once:.4f} {twice:.4f} {samples}")


main()
