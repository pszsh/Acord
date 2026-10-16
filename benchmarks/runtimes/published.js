const fs = require("fs");
const util = require("util");

function runOnce(program, script, size) {
    const chunks = [];
    const write = (chunk) => {
        chunks.push(typeof chunk === "string" ? Buffer.from(chunk, "utf8") : Buffer.from(chunk));
        return true;
    };
    const stand_in = { argv: [process.argv[0], script, size], stdout: { write } };
    const console_in = { log: (...args) => write(util.format(...args) + "\n") };
    program(stand_in, console_in, require);
    return Buffer.concat(chunks);
}

function timed(code, script, size, times) {
    const at = performance.now();
    const outputs = [];
    for (let k = 0; k < times; k++) outputs.push(runOnce(code, script, size));
    return [performance.now() - at, outputs];
}

function main() {
    const [script, size, budget, written] = process.argv.slice(2);
    const source = fs.readFileSync(script, "utf8").replace(/^#!.*/, "");
    const code = new Function("process", "console", "require", source);
    let once = Infinity;
    let twice = Infinity;
    let samples = 0;
    let output;
    const started = performance.now();
    while (samples < 5 || (performance.now() - started) / 1000 < Number(budget)) {
        const [one, first] = timed(code, script, size, 1);
        const [two, both] = timed(code, script, size, 2);
        if (!both[0].equals(first[0]) || !both[1].equals(first[0])) {
            throw new Error(`${script} printed one thing run once and another run twice`);
        }
        once = Math.min(once, one);
        twice = Math.min(twice, two);
        output = first[0];
        samples += 1;
        if (samples >= 200) break;
    }
    fs.writeFileSync(written, output);
    console.log(`${once.toFixed(4)} ${twice.toFixed(4)} ${samples}`);
}

main();
