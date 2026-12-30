let root = std::env::temp_dir().join(format!("acord-whereabouts-{}", std::process::id()))
let inside = root.join("clone").join("src")
let linked = root.join("linked")
std::fs::create_dir_all(&inside).unwrap()
std::fs::create_dir_all(&linked).unwrap()
std::fs::create_dir_all(root.join("clone").join(".git").join("worktrees").join("linked")).unwrap()
std::fs::write(root.join("clone").join(".git").join("HEAD"), "ref: refs/heads/fix/pane\n").unwrap()
std::fs::write(root.join("clone").join(".git").join("worktrees").join("linked").join("HEAD"), "3e86d896c4f4f9abcf8b284f28c73bc0d5c17a24\n").unwrap()
std::fs::write(linked.join(".git"), "gitdir: ../clone/.git/worktrees/linked\n").unwrap()

seed branch_of {
    make branch_of(&inside) when Some("fix/pane".to_string())
    break branch_of(&linked) when Some("fix/pane".to_string())

    as detached
    make detached(&linked) when Some("3e86d89".to_string())
    break detached(&inside) when Some("3e86d89".to_string())

    seed Whereabouts::of as at {
        make at(&inside, Some(&root)) when Whereabouts { folder: "src".to_string(), branch: Some("fix/pane".to_string()) }
        break at(&inside, Some(&inside)) when Whereabouts { folder: "src".to_string(), branch: Some("fix/pane".to_string()) }
    }
}
