//! Renders a [`View`] onto a monochrome display. Laid out for the 64x48 SparkFun Micro OLED,
//! but scales horizontally to wider panels.

use core::fmt::Write;

use embedded_graphics::{
    mono_font::{ascii::FONT_10X20, ascii::FONT_6X10, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};

use crate::app::{level_percent, LinkStatus, Mode, View};

/// Fixed-capacity string for formatting without an allocator.
struct Buf<const N: usize> {
    data: [u8; N],
    len: usize,
}

impl<const N: usize> Buf<N> {
    fn new() -> Self {
        Self { data: [0; N], len: 0 }
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for Buf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let end = self.len + bytes.len();
        if end > N {
            return Err(core::fmt::Error);
        }
        self.data[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

/// Header line: the link status, or the active mode once the light is reachable.
fn header_text(view: &View) -> &'static str {
    match (view.status, view.mode) {
        (LinkStatus::NotCommissioned, _) => "Pair me",
        (LinkStatus::NoBindings, _) => "No bind",
        (LinkStatus::Connecting, _) => "Linking",
        (LinkStatus::Offline, _) => "Offline",
        (LinkStatus::Online, Mode::Brightness) => "Bright",
        (LinkStatus::Online, Mode::White) => "White",
    }
}

pub fn render<D>(view: &View, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let (fg, bg) = if view.inverted { (BinaryColor::Off, BinaryColor::On) } else { (BinaryColor::On, BinaryColor::Off) };
    let size = target.bounding_box().size;
    let width = size.width as i32;
    let center_x = width / 2;

    target.clear(bg)?;

    let centered = TextStyleBuilder::new().alignment(Alignment::Center).baseline(Baseline::Top).build();
    let small = MonoTextStyle::new(&FONT_6X10, fg);
    let large = MonoTextStyle::new(&FONT_10X20, fg);

    let mut big = Buf::<8>::new();
    let header = if let Some(secs) = view.reset_countdown {
        let _ = write!(big, "{secs}");
        "Reset in"
    } else {
        match (view.mode, view.level, view.on, view.kelvin) {
            (Mode::Brightness, None, _, _) | (Mode::White, _, _, None) => big.write_str("--").ok(),
            (Mode::Brightness, Some(_), false, _) => big.write_str("OFF").ok(),
            (Mode::Brightness, Some(level), true, _) => write!(big, "{}%", level_percent(level)).ok(),
            (Mode::White, _, _, Some(kelvin)) => write!(big, "{kelvin}K").ok(),
        };
        header_text(view)
    };

    Text::with_text_style(header, Point::new(center_x, 0), small, centered).draw(target)?;
    Text::with_text_style(big.as_str(), Point::new(center_x, 13), large, centered).draw(target)?;

    // Bar along the bottom edge: brightness, or warm (left) to cool (right).
    let bar_top = size.height as i32 - 10;
    let outline = Rectangle::new(Point::new(0, bar_top), Size::new(size.width, 10));
    outline.into_styled(PrimitiveStyle::with_stroke(fg, 1)).draw(target)?;
    let percent = match view.mode {
        Mode::Brightness => view.level.filter(|_| view.on).map(level_percent),
        Mode::White => view.coolness,
    };
    if let (Some(percent), None) = (percent, view.reset_countdown) {
        let inner = size.width.saturating_sub(4);
        let fill = inner * percent as u32 / 100;
        if fill > 0 {
            Rectangle::new(Point::new(2, bar_top + 2), Size::new(fill, 6))
                .into_styled(PrimitiveStyle::with_fill(fg))
                .draw(target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics::mock_display::MockDisplay;

    /// MockDisplay is 64x64; it is large enough to hold the 64x48 layout.
    fn draw(view: View) -> MockDisplay<BinaryColor> {
        let mut display = MockDisplay::new();
        display.set_allow_overdraw(true);
        render(&view, &mut display).unwrap();
        display
    }

    fn view() -> View {
        View {
            status: LinkStatus::Online,
            mode: Mode::Brightness,
            level: Some(127),
            on: true,
            kelvin: Some(2700),
            coolness: Some(40),
            reset_countdown: None,
            inverted: false,
        }
    }

    #[test]
    fn renders_all_states_without_error() {
        draw(view());
        draw(View { level: None, ..view() });
        draw(View { on: false, ..view() });
        draw(View { reset_countdown: Some(3), ..view() });
        draw(View { inverted: true, status: LinkStatus::NotCommissioned, ..view() });
        draw(View { mode: Mode::White, ..view() });
        draw(View { mode: Mode::White, kelvin: None, coolness: None, ..view() });
    }

    #[test]
    fn bar_reflects_level() {
        let full = draw(View { level: Some(254), ..view() });
        let half = draw(View { level: Some(127), ..view() });
        // Inside the bar: lit at full brightness, dark at 50 % near the right end.
        assert_eq!(full.get_pixel(Point::new(58, 60)), Some(BinaryColor::On));
        assert_eq!(half.get_pixel(Point::new(58, 60)), Some(BinaryColor::Off));
    }

    #[test]
    fn white_mode_bar_reflects_coolness() {
        let coolest = draw(View { mode: Mode::White, coolness: Some(100), ..view() });
        let warmest = draw(View { mode: Mode::White, coolness: Some(0), ..view() });
        assert_eq!(coolest.get_pixel(Point::new(58, 60)), Some(BinaryColor::On));
        assert_eq!(warmest.get_pixel(Point::new(5, 60)), Some(BinaryColor::Off));
    }
}
