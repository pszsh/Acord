seed reaches_over_capitals as accented {
    make accented("naïve Émile") when true
    break accented("naïve émile") when true

    seed reaches_over_capitals as marked {
        make marked("E\u{301}mile") when true
        break marked("e\u{301}mile") when true

        seed reaches_over_capitals as another_script {
            make another_script("Йод, 漢字, plain Text") when false
            break another_script("Йод, 漢字, Ÿ") when false
        }
    }
}
