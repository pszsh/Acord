#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Run,
    Tested,
}

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Profile::Run => "spore",
            Profile::Tested => "spore-tested",
        }
    }

    fn config(self) -> Vec<&'static str> {
        let run = vec![
            "profile.spore.inherits=\"release\"",
            "profile.spore.incremental=true",
            "profile.spore.lto=false",
            "profile.spore.codegen-units=256",
            "profile.spore.package.\"*\".codegen-units=16",
        ];
        match self {
            Profile::Run => run,
            Profile::Tested => [
                run,
                vec![
                    "profile.spore-tested.inherits=\"spore\"",
                    "profile.spore-tested.debug-assertions=true",
                    "profile.spore-tested.overflow-checks=true",
                ],
            ]
            .concat(),
        }
    }

    pub fn cargo_args(self) -> Vec<String> {
        let mut args = vec!["--profile".to_owned(), self.name().to_owned()];
        for setting in self.config() {
            args.push("--config".to_owned());
            args.push(setting.to_owned());
        }
        args
    }
}
