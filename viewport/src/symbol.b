let unknown = (Half::Unknown, Half::Unknown)

seed parts_seen as seen {
    make seen((Half::Passed, Half::Failed), false, false, false) when ["passed", "failed", "passed", "failed"]
    break seen((Half::Failed, Half::Unknown), false, false, false) when ["passed", "failed", "passed", "failed"]

    seed parts_seen as joined {
        make joined((Half::Passed, Half::Failed), true, false, false) when ["passed", "failed", "passed", "passed"]
        break joined((Half::Passed, Half::Failed), false, false, false) when ["passed", "failed", "passed", "passed"]
    }

    seed parts_seen as holed {
        make holed((Half::Passed, Half::Passed), false, true, false) when ["passed", "hole", "passed", "passed"]
        break holed((Half::Passed, Half::Passed), false, false, false) when ["passed", "hole", "passed", "passed"]
    }

    seed parts_seen as running {
        make running(unknown, false, false, true) when ["running", "running", "running", "running"]
        break running(unknown, false, false, false) when ["running", "running", "running", "running"]
    }
}
