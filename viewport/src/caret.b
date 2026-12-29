seed row_once_recoloured as above_the_screen {
    make above_the_screen(3, 100) when -97
    break above_the_screen(4, 100) when -97

    seed row_once_recoloured as on_the_screen {
        make on_the_screen(9, 4) when 5
        break on_the_screen(9, 5) when 5
    }
}
