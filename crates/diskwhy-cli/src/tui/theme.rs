//! 配色（效果图 term2.html 的 charm 那一套）。真彩色终端用原色；只有 256 色时换成最接近的 xterm 256 色。
//! 背景永远用终端自己的（不铺满屏的底色）。

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub fg: Color,
    pub dim: Color,
    pub faint: Color,
    pub pink: Color,
    pub purple: Color,
    pub mint: Color,
    pub white: Color,
}

const FG: (u8, u8, u8) = (0xe7, 0xe2, 0xf2);
const DIM: (u8, u8, u8) = (0x8a, 0x84, 0xa3);
const FAINT: (u8, u8, u8) = (0x3b, 0x38, 0x50);
const PINK: (u8, u8, u8) = (0xff, 0x7a, 0xc6);
const PURPLE: (u8, u8, u8) = (0x8b, 0x6c, 0xf6);
const MINT: (u8, u8, u8) = (0x7e, 0xe0, 0xc3);
const WHITE: (u8, u8, u8) = (0xff, 0xff, 0xff);

impl Theme {
    pub fn new(truecolor: bool) -> Self {
        let c = |rgb: (u8, u8, u8)| if truecolor { Color::Rgb(rgb.0, rgb.1, rgb.2) } else { Color::Indexed(to_256(rgb)) };
        Theme { fg: c(FG), dim: c(DIM), faint: c(FAINT), pink: c(PINK), purple: c(PURPLE), mint: c(MINT), white: c(WHITE) }
    }
    pub fn s(&self, fg: Color) -> Style {
        Style::new().fg(fg)
    }
    pub fn b(&self, fg: Color) -> Style {
        Style::new().fg(fg).add_modifier(Modifier::BOLD)
    }
}

/// 终端认不认真彩色。Windows 10 1703 起的控制台（conhost）和 Windows Terminal 都认；别处看 COLORTERM / 常见终端的环境变量。
pub fn detect_truecolor() -> bool {
    if let Ok(v) = std::env::var("COLORTERM") {
        let v = v.to_ascii_lowercase();
        if v.contains("truecolor") || v.contains("24bit") {
            return true;
        }
    }
    if std::env::var_os("WT_SESSION").is_some() {
        return true;
    }
    if let Ok(t) = std::env::var("TERM_PROGRAM") {
        if ["vscode", "WezTerm", "iTerm.app", "Hyper", "Tabby"].contains(&t.as_str()) {
            return true;
        }
    }
    match std::env::var("TERM") {
        // 明说只有 256 色 / 16 色的终端（比如 Windows 上的 mintty 设了 xterm-256color 又没设 COLORTERM）
        Ok(t) if t.contains("256color") || t == "xterm" || t == "screen" => false,
        _ => cfg!(windows),
    }
}

/// RGB → 最接近的 xterm 256 色（6×6×6 色块或 24 级灰）。
pub fn to_256((r, g, b): (u8, u8, u8)) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| -> usize { (0..6).min_by_key(|&i| (STEPS[i] as i32 - v as i32).abs()).unwrap() };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = (16 + 36 * ri + 6 * gi + bi) as u8;
    let cube_rgb = (STEPS[ri], STEPS[gi], STEPS[bi]);
    let avg = (r as u32 + g as u32 + b as u32) / 3;
    let gi2 = (((avg as i32 - 8).max(0) + 5) / 10).min(23) as u8;
    let gray = 232 + gi2;
    let gv = 8 + 10 * gi2;
    let d = |a: (u8, u8, u8)| -> i32 {
        let (dr, dg, db) = (a.0 as i32 - r as i32, a.1 as i32 - g as i32, a.2 as i32 - b as i32);
        dr * dr + dg * dg + db * db
    };
    if d((gv, gv, gv)) < d(cube_rgb) {
        gray
    } else {
        cube
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_256_is_close() {
        assert_eq!(to_256((0xff, 0x7a, 0xc6)), 212); // 粉 → #ff87d7
        assert_eq!(to_256((0x7e, 0xe0, 0xc3)), 115); // 薄荷 → #87d7af
        assert_eq!(to_256((0xff, 0xff, 0xff)), 231);
        // 灰色系走 24 级灰
        let f = to_256((0x3b, 0x38, 0x50));
        assert!(f == 238 || f == 59 || f == 60, "faint → {f}");
        let t = Theme::new(false);
        assert!(matches!(t.pink, Color::Indexed(_)));
        assert!(matches!(Theme::new(true).pink, Color::Rgb(0xff, 0x7a, 0xc6)));
    }
}
