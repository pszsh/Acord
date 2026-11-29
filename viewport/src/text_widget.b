```rust
fn tops_of_two_lines(first: &str) -> Vec<f32> {
    crate::fonts::install();
    let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
    let system = system.raw();
    let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(14.0, 20.0));
    let attrs = iced_graphics::text::to_attributes(crate::fonts::TEXT_FONT);
    buffer.set_rich_text(system, [(format!("{first}\nb").as_str(), attrs.clone())], &attrs, cosmic_text::Shaping::Advanced, None);
    buffer.shape_until_scroll(system, false);
    let shown = |widget_y: f32| LineMetric { widget_y, viewport_y: widget_y, visual_rows: 1, shift: 0.0 };
    line_spans(&buffer, &[shown(0.0), shown(20.0), LineMetric::default()], 0, &[], 20.0, 3.0, 0.0, &|_| false).0.iter().map(|span| span.top).collect()
}


```

seed line_spans {
    make tops_of_two_lines("Été") when [3, 23]
    break tops_of_two_lines("été") when [3, 23]
}
