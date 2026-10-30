use iced_wgpu::core::layout::{self, Layout};
use iced_wgpu::core::mouse::{self, ScrollDelta};
use iced_wgpu::core::widget::{tree, Operation, Tree, Widget};
use iced_wgpu::core::{overlay, renderer, Clipboard, Element, Event, Length, Rectangle, Shell, Size, Vector};

pub struct WheelCatcher<'a, Message, Theme> {
    content: Element<'a, Message, Theme, iced_wgpu::Renderer>,
    on_wheel: Box<dyn Fn(ScrollDelta) -> Message + 'a>,
}

pub fn catch<'a, Message, Theme>(
    content: impl Into<Element<'a, Message, Theme, iced_wgpu::Renderer>>,
    on_wheel: impl Fn(ScrollDelta) -> Message + 'a,
) -> WheelCatcher<'a, Message, Theme> {
    WheelCatcher { content: content.into(), on_wheel: Box::new(on_wheel) }
}

impl<Message, Theme> Widget<Message, Theme, iced_wgpu::Renderer> for WheelCatcher<'_, Message, Theme> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::stateless()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced_wgpu::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced_wgpu::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced_wgpu::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget_mut()
            .update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        if shell.is_event_captured() {
            return;
        }
        if let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event
            && cursor.is_over(layout.bounds())
        {
            shell.publish((self.on_wheel)(*delta));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced_wgpu::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced_wgpu::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced_wgpu::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced_wgpu::Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a, Theme: 'a> From<WheelCatcher<'a, Message, Theme>> for Element<'a, Message, Theme, iced_wgpu::Renderer> {
    fn from(catcher: WheelCatcher<'a, Message, Theme>) -> Self {
        Element::new(catcher)
    }
}
