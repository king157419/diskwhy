//! 文字小工具：显示宽度（中文占两格）、截断、大小 / 数量的写法、半格像素大数字。

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 终端里占几格（中文、全角符号两格；其余一格）。
pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// 截到最多 `max` 格；截掉了就用 `…` 结尾（`…` 占一格）。不会把一个中文字切成半个。
pub fn fit(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw > max - 1 {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// 规则里“这是什么”的一句话常常很长：取第一小句（到第一个逗号 / 句号 / 分号 / 括号为止）。
pub fn first_clause(s: &str) -> String {
    let s = s.trim();
    let cut = s.find(['，', '。', '；', '（', '(', ',', ';', '：']).unwrap_or(s.len());
    let head = s[..cut].trim();
    if head.is_empty() {
        s.to_string()
    } else {
        head.to_string()
    }
}

const KB: f64 = 1024.0;
const MB: f64 = 1024.0 * 1024.0;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// 列表里的大小：`2.7 GB`、`853 MB`、`12 KB`（1024 进位，和 Windows 资源管理器一样）。
pub fn size(b: u64) -> String {
    let v = b as f64;
    if v >= GB * 0.995 {
        format!("{:.1} GB", v / GB)
    } else if v >= MB {
        format!("{:.0} MB", (v / MB).min(1023.0))
    } else if v >= KB {
        format!("{:.0} KB", (v / KB).min(1023.0))
    } else {
        format!("{b} B")
    }
}

/// 总是用 GB、一位小数：`31.5 GB`。
pub fn gb(b: u64) -> String {
    format!("{} GB", gb_num(b))
}

/// GB 的数字部分（一位小数；不到 0.1 GB 时两位，免得写成 0.0）。
pub fn gb_num(b: u64) -> String {
    let v = b as f64 / GB;
    if v > 0.0 && v < 0.095 {
        format!("{v:.2}")
    } else {
        format!("{v:.1}")
    }
}

/// 大数字用的 GB 写法：一千以上不要小数（不然太宽）。
pub fn big_gb(b: u64) -> String {
    let v = b as f64 / GB;
    if v >= 999.95 {
        format!("{v:.0}")
    } else {
        gb_num(b)
    }
}

/// 文件个数的大白话：`8532 个`、`12.3 万个`、`105 万个`。
pub fn count_cn(n: u64) -> String {
    if n < 10_000 {
        format!("{n} 个")
    } else if n < 1_000_000 {
        format!("{:.1} 万个", n as f64 / 10_000.0)
    } else {
        format!("{} 万个", n / 10_000)
    }
}

/// 半格像素数字（和效果图 term2.html 的 `DIG` 同一套 5×6 字形；`.` 是 2×6）。
const DIG: &[(char, [&str; 6])] = &[
    ('0', [" ### ", "#   #", "#   #", "#   #", "#   #", " ### "]),
    ('1', ["  #  ", " ##  ", "  #  ", "  #  ", "  #  ", " ### "]),
    ('2', [" ### ", "#   #", "   # ", "  #  ", " #   ", "#####"]),
    ('3', ["#### ", "    #", " ### ", "    #", "    #", "#### "]),
    ('4', ["   # ", "  ## ", " # # ", "#####", "   # ", "   # "]),
    ('5', ["#####", "#    ", "#### ", "    #", "    #", "#### "]),
    ('6', [" ### ", "#    ", "#### ", "#   #", "#   #", " ### "]),
    ('7', ["#####", "    #", "   # ", "  #  ", " #   ", " #   "]),
    ('8', [" ### ", "#   #", " ### ", "#   #", "#   #", " ### "]),
    ('9', [" ### ", "#   #", "#   #", " ####", "    #", " ### "]),
    ('.', ["  ", "  ", "  ", "  ", "  ", "# "]),
];

/// 把数字画成 3 行半格字（▀ ▄ █），每个字后面空一格（和效果图的 `bigNum` 一样）。
/// 返回三行字符串（空白处是空格）和总宽度（含最后那一格空）。认不得的字符跳过。
pub fn big_rows(s: &str) -> ([String; 3], usize) {
    let mut rows = [String::new(), String::new(), String::new()];
    let mut w = 0;
    for c in s.chars() {
        let Some((_, gl)) = DIG.iter().find(|(k, _)| *k == c) else { continue };
        let gw = gl[0].len();
        for (r, row) in rows.iter_mut().enumerate() {
            let (top, bot) = (gl[r * 2].as_bytes(), gl[r * 2 + 1].as_bytes());
            for i in 0..gw {
                row.push(match (top[i] == b'#', bot[i] == b'#') {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                });
            }
            row.push(' ');
        }
        w += gw + 1;
    }
    (rows, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_and_fit() {
        assert_eq!(width("网易云音乐缓存"), 14);
        assert_eq!(width("VS Code 缓存"), 12);
        assert_eq!(fit("网易云音乐缓存", 14), "网易云音乐缓存");
        // 13 格放不下 7 个中文：6 个字（12 格）+ …
        assert_eq!(fit("网易云音乐缓存", 13), "网易云音乐缓…");
        assert_eq!(width(&fit("网易云音乐缓存", 13)), 13);
        // 奇数格时不会切半个字
        assert_eq!(fit("网易云音乐缓存", 8), "网易云…");
        assert!(width(&fit("abc网易云", 6)) <= 6);
        assert_eq!(first_clause("听歌时自动缓存的歌，再听要重新下载。"), "听歌时自动缓存的歌");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(2_900_000_000), "2.7 GB");
        assert_eq!(size(853 * 1024 * 1024), "853 MB");
        assert_eq!(size(1000 * 1024 * 1024), "1000 MB");
        assert_eq!(size(1023 * 1024 * 1024), "1.0 GB");
        assert_eq!(size(12 * 1024), "12 KB");
        assert_eq!(gb(33_822_867_456), "31.5 GB");
        assert_eq!(gb_num(50 << 20), "0.05");
        assert_eq!(big_gb(25_018_184_909), "23.3");
        assert_eq!(count_cn(8532), "8532 个");
        assert_eq!(count_cn(123_456), "12.3 万个");
        assert_eq!(count_cn(1_050_000), "105 万个");
    }

    #[test]
    fn big_digits_match_mockup_font() {
        let (rows, w) = big_rows("23.3");
        // 每个数字 5 宽 + 1 空，点 2 宽 + 1 空
        assert_eq!(w, 6 + 6 + 3 + 6);
        assert_eq!(rows[0], "▄▀▀▀▄ ▀▀▀▀▄    ▀▀▀▀▄ ");
        assert_eq!(rows[1], "  ▄▀   ▀▀▀▄     ▀▀▀▄ ");
        assert_eq!(rows[2], "▄█▄▄▄ ▄▄▄▄▀ ▄  ▄▄▄▄▀ ");
    }
}
