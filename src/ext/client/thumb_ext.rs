use super::*;

fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    out.extend_from_slice(&png_crc32(chunk_type, data).to_be_bytes());
}

pub fn rreturn_encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let row_bytes = (width as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(height as usize)?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return None;
    }
    let mut raw = Vec::with_capacity((row_bytes + 1).checked_mul(height as usize)?);
    for y in 0..(height as usize) {
        let row = &rgba[(y * row_bytes)..((y + 1) * row_bytes)];
        // PNG Sub filter (type 1): sharp compression on real world frames.
        raw.push(1u8);
        for i in 0..row_bytes {
            let left = if i >= 4 { row[i - 4] } else { 0 };
            raw.push(row[i].wrapping_sub(left));
        }
    }
    let idat = horizon_world::compression::Compression::Zlib.encode(&raw).ok()?;
    let mut out = Vec::with_capacity(idat.len() + 64);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit
    ihdr[9] = 6; // RGBA
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &idat);
    push_png_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

pub fn rreturn_decode_png_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, rgba) = horizon_client::hud::decode_cache::decode_cached(bytes).ok()?;
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || w > 1024 || h > 1024 || rgba.len() != expected {
        return None;
    }
    Some((w, h, rgba))
}

pub trait ThumbExt {
    fn rreturn_can_queue_thumb(&self) -> bool;
    fn rreturn_queue_thumb_capture(&mut self, sentinel_path: std::path::PathBuf) -> bool;
    fn rreturn_take_thumb_capture(&mut self, sentinel_path: &std::path::Path) -> Option<(u32, u32, Vec<u8>)>;
    fn rreturn_upload_thumb_texture(&mut self, tex_id: &str, width: u32, height: u32, rgba: &[u8]) -> bool;
    fn rreturn_free_thumb_texture(&mut self, tex_id: &str);
    fn rreturn_draw_thumb_clipped(
        &self,
        draw: &mut horizon_client::hud::HudBatch,
        tex_id: &str,
        rect: [f32; 4],
        clip: [f32; 4],
        argb: u32,
    ) -> bool;
}

impl ThumbExt for Game<'_> {
    fn rreturn_can_queue_thumb(&self) -> bool {
        if !self.options.execution_role.is_client()
            || self.screenshot_sequence.is_some()
            || self.export.is_some()
        {
            return false;
        }
        self.renderer.as_ref().is_some_and(|r| {
            !r.suspended && r.screenshot.is_none() && r.screenshot_result.is_none()
        })
    }

    fn rreturn_queue_thumb_capture(&mut self, sentinel_path: std::path::PathBuf) -> bool {
        if !self.rreturn_can_queue_thumb() {
            return false;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return false;
        };
        renderer.screenshot = Some(horizon_client::gfx::ScreenshotRequest {
            path: sentinel_path,
            size: None,
            scaled: false,
            background: true,
        });
        true
    }

    fn rreturn_take_thumb_capture(&mut self, sentinel_path: &std::path::Path) -> Option<(u32, u32, Vec<u8>)> {
        let renderer = self.renderer.as_mut()?;
        let matches = matches!(
            renderer.screenshot_result.as_ref(),
            Some(Ok(pending)) if pending.path == sentinel_path
        );
        if !matches {
            return None;
        }
        let Some(Ok(mut pending)) = renderer.screenshot_result.take() else {
            return None;
        };
        let img = pending.image_mut();
        let w = img.width;
        let h = img.height;
        let rgba = std::mem::take(&mut img.rgba);
        Some((w, h, rgba))
    }

    fn rreturn_upload_thumb_texture(&mut self, tex_id: &str, width: u32, height: u32, rgba: &[u8]) -> bool {
        let Ok(id) = mod_api::Identifier::parse(tex_id) else {
            return false;
        };
        if self.dynamic_textures.lookup(tex_id).is_some() {
            return self
                .dynamic_textures
                .update(Some("rreturn"), &id, [width, height], rgba)
                .is_ok();
        }
        let mut sampler = mod_api::DynamicTextureSampler::default();
        sampler.filter = mod_api::DynamicTextureFilter::Linear;
        sampler.address = mod_api::DynamicTextureAddress::ClampToEdge;
        self.dynamic_textures
            .create_with_sampler(&self.gui.atlas, Some("rreturn"), &id, [width, height], rgba, sampler)
            .is_ok()
    }

    fn rreturn_free_thumb_texture(&mut self, tex_id: &str) {
        if let Ok(id) = mod_api::Identifier::parse(tex_id) {
            let _ = self.dynamic_textures.free(Some("rreturn"), &id);
        }
    }

    fn rreturn_draw_thumb_clipped(
        &self,
        draw: &mut horizon_client::hud::HudBatch,
        tex_id: &str,
        rect: [f32; 4],
        clip: [f32; 4],
        argb: u32,
    ) -> bool {
        let Some((handle, [w, h])) = self.dynamic_textures.lookup(tex_id) else {
            return false;
        };
        if rect[2] <= 0.0 || rect[3] <= 0.0 {
            return true;
        }
        let x0 = rect[0].max(clip[0]);
        let y0 = rect[1].max(clip[1]);
        let x1 = (rect[0] + rect[2]).min(clip[0] + clip[2]);
        let y1 = (rect[1] + rect[3]).min(clip[1] + clip[3]);
        if x1 <= x0 || y1 <= y0 {
            return true;
        }
        let u0 = ((x0 - rect[0]) / rect[2]).clamp(0.0, 1.0);
        let v0 = ((y0 - rect[1]) / rect[3]).clamp(0.0, 1.0);
        let u1 = ((x1 - rect[0]) / rect[2]).clamp(0.0, 1.0);
        let v1 = ((y1 - rect[1]) / rect[3]).clamp(0.0, 1.0);
        let r = horizon_client::hud::Rect {
            u0,
            v0,
            u1,
            v1,
            w,
            h,
        };
        let [a, red, green, blue] = argb.to_be_bytes();
        let color = horizon_client::hud::rgba(red, green, blue, a);
        let start = draw.vertices.len();
        draw.rect_uv(x0, y0, x1 - x0, y1 - y0, r, color);
        draw.blend_since(start, horizon_client::hud::Blend::DynamicTexture(handle));
        true
    }
}
