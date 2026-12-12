seed reach {
    make reach(crate::turn::Sense::Back, 2) when -2
    break reach(crate::turn::Sense::Forward, 2) when -2
}

seed length {
    make length(crate::turn::TURNS * crate::turn::Turn::UNIT) when 3
    break length(crate::turn::Turn::UNIT) when 3
}
