//! Детерминированный генератор иконок Nox (Graphite & Violet Eclipse).
//!
//! Используется как в `build.rs` для создания `icons/icon.ico` и PNG-иконок
//! приложения без хранения бинарных артефактов в git, так и во время работы
//! для динамического обновления иконки системного трея.

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconStyle {
    /// Основная иконка приложения и активного состояния в трее.
    Active,
    /// Спокойная графитовая иконка остановленного состояния в трее.
    Idle,
}

/// Рендерит квадратную RGBA-иконку размером `size x size` с 4x суперсэмплингом.
#[allow(dead_code)]
pub fn render_rgba(size: u32, style: IconStyle) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let inv_size = 1.0 / (size as f32);

    for py in 0..size {
        for px in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            // 4x4 суперсэмплинг для гладких границ на малых размерах (16x16, 32x32)
            for sy in 0..4u32 {
                for sx in 0..4u32 {
                    let fx = (px as f32 + (sx as f32 + 0.5) * 0.25) * inv_size;
                    let fy = (py as f32 + (sy as f32 + 0.5) * 0.25) * inv_size;
                    let (r, g, b, a) = sample_pixel(fx * 2.0 - 1.0, fy * 2.0 - 1.0, style);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let alpha = acc_a / 16.0;
            let idx = ((py * size + px) * 4) as usize;
            if alpha > 1e-4 {
                let inv_a = 1.0 / acc_a;
                out[idx] = to_u8(acc_r * inv_a);
                out[idx + 1] = to_u8(acc_g * inv_a);
                out[idx + 2] = to_u8(acc_b * inv_a);
                out[idx + 3] = to_u8(alpha);
            }
        }
    }

    out
}

fn sample_pixel(x: f32, y: f32, style: IconStyle) -> (f32, f32, f32, f32) {
    let dist = (x * x + y * y).sqrt();
    if dist > 0.96 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    let is_active = matches!(style, IconStyle::Active);

    // Графитовый медальон с мягким внутренним фиолетовым свечением
    let t = ((y + 1.0) * 0.5).clamp(0.0, 1.0);
    let mut r = lerp(0.115, 0.068, t);
    let mut g = lerp(0.122, 0.072, t);
    let mut b = lerp(0.165, 0.102, t);

    if is_active {
        let glow = (1.0 - (dist / 0.92).min(1.0)).powf(1.8);
        r += 0.26 * glow;
        g += 0.14 * glow;
        b += 0.48 * glow;
    }

    // Тонкий внешний обод
    if dist > 0.85 {
        if is_active {
            r = lerp(r, 0.655, 0.62);
            g = lerp(g, 0.545, 0.62);
            b = lerp(b, 0.980, 0.62);
        } else {
            r = lerp(r, 0.45, 0.35);
            g = lerp(g, 0.47, 0.35);
            b = lerp(b, 0.56, 0.35);
        }
    }

    // Полумесяц Nox (вычитание смещённого круга из основного диска)
    let outer_d = ((x + 0.06).powi(2) + (y - 0.02).powi(2)).sqrt();
    let inner_d = ((x - 0.22).powi(2) + (y + 0.16).powi(2)).sqrt();
    if outer_d <= 0.52 && inner_d >= 0.42 {
        if is_active {
            r = 0.960;
            g = 0.953;
            b = 1.000;
        } else {
            r = 0.635;
            g = 0.655;
            b = 0.745;
        }
    }

    // Призматическая звезда внутри выемки затмения
    let sx = (x - 0.26).abs();
    let sy = (y + 0.18).abs();
    let star = (sx.powf(0.55) + sy.powf(0.55)).powf(1.0 / 0.55);
    if star <= 0.21 {
        if is_active {
            r = 0.867;
            g = 0.839;
            b = 0.996;
        } else {
            r = 0.545;
            g = 0.361;
            b = 0.965;
        }
    }

    // Индикатор состояния в правом нижнем секторе
    let dot_d = ((x - 0.56).powi(2) + (y - 0.56).powi(2)).sqrt();
    if dot_d <= 0.16 {
        if is_active {
            r = 0.545;
            g = 0.361;
            b = 0.965;
        } else {
            r = 0.39;
            g = 0.41;
            b = 0.49;
        }
    }

    (r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), 1.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Кодирует RGBA-буфер в стандартный PNG (RFC 2083 + zlib stored DEFLATE).
#[allow(dead_code)]
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    debug_assert_eq!(rgba.len(), (width * height * 4) as usize);

    let mut raw = Vec::with_capacity((height * (1 + width * 4)) as usize);
    let row_bytes = (width * 4) as usize;
    for y in 0..height as usize {
        raw.push(0u8); // Filter type 0 (None)
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    let zlib = encode_zlib_stored(&raw);

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Собирает многоразмерный Windows `.ico` (16, 32, 48, 128 BMP-DIB + 256 PNG).
#[allow(dead_code)]
pub fn encode_ico(style: IconStyle) -> Vec<u8> {
    let dib_sizes: [u32; 4] = [16, 32, 48, 128];
    let mut entries: Vec<(u8, u8, Vec<u8>)> = Vec::with_capacity(5);

    for size in dib_sizes {
        let rgba = render_rgba(size, style);
        let dib = encode_ico_dib(size, &rgba);
        entries.push((size as u8, size as u8, dib));
    }

    let rgba_256 = render_rgba(256, style);
    let png_256 = encode_png(256, 256, &rgba_256);
    entries.push((0, 0, png_256)); // 0 означает 256px по спецификации ICO

    let count = entries.len() as u16;
    let header_size = 6usize + entries.len() * 16;
    let total_data: usize = entries.iter().map(|e| e.2.len()).sum();

    let mut ico = Vec::with_capacity(header_size + total_data);
    ico.extend_from_slice(&0u16.to_le_bytes()); // Reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // Type = ICON
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_size as u32;
    for (w, h, data) in &entries {
        ico.push(*w);
        ico.push(*h);
        ico.push(0); // ColorCount
        ico.push(0); // Reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // Planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // BitCount
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, _, data) in entries {
        ico.extend_from_slice(&data);
    }

    ico
}

fn encode_ico_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let xor_size = (size * size * 4) as usize;
    let and_row_bytes = (size.div_ceil(32) * 4) as usize;
    let and_size = and_row_bytes * size as usize;

    let mut dib = Vec::with_capacity(40 + xor_size + and_size);
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&((xor_size + and_size) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Bottom-up BGRA pixels
    for y in (0..size as usize).rev() {
        for x in 0..size as usize {
            let idx = (y * size as usize + x) * 4;
            dib.push(rgba[idx + 2]); // B
            dib.push(rgba[idx + 1]); // G
            dib.push(rgba[idx]); // R
            dib.push(rgba[idx + 3]); // A
        }
    }

    // Bottom-up 1bpp AND mask (1 = transparent, 0 = opaque)
    for y in (0..size as usize).rev() {
        let mut row = vec![0u8; and_row_bytes];
        for x in 0..size as usize {
            let alpha = rgba[(y * size as usize + x) * 4 + 3];
            if alpha == 0 {
                row[x / 8] |= 1u8 << (7 - (x % 8));
            }
        }
        dib.extend_from_slice(&row);
    }

    dib
}

fn write_png_chunk(dst: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    dst.extend_from_slice(&(data.len() as u32).to_be_bytes());
    dst.extend_from_slice(kind);
    dst.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    let crc = crc32_ieee(&crc_input);
    dst.extend_from_slice(&crc.to_be_bytes());
}

fn encode_zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + (data.len() / 65535 + 1) * 5 + 6);
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: no dict, fastest, FCHECK valid (0x7801 % 31 == 0)

    if data.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut offset = 0usize;
        while offset < data.len() {
            let chunk_len = (data.len() - offset).min(65535);
            let is_final = offset + chunk_len >= data.len();
            out.push(if is_final { 0x01 } else { 0x00 });
            let len_u16 = chunk_len as u16;
            out.extend_from_slice(&len_u16.to_le_bytes());
            out.extend_from_slice(&(!len_u16).to_le_bytes());
            out.extend_from_slice(&data[offset..offset + chunk_len]);
            offset += chunk_len;
        }
    }

    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_png_header_and_trailer() {
        let rgba = render_rgba(32, IconStyle::Active);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        let png = encode_png(32, 32, &rgba);
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn generates_valid_multi_size_ico() {
        let ico = encode_ico(IconStyle::Active);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 5, 0]);
        assert!(ico.len() > 4096);
    }

    #[test]
    fn active_and_idle_icons_differ() {
        let active = render_rgba(32, IconStyle::Active);
        let idle = render_rgba(32, IconStyle::Idle);
        assert_ne!(active, idle);
    }
}
