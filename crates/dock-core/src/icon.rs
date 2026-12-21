use std::collections::HashMap;

/// Decoded premultiplied-alpha BGRA icon bitmap ready for GPU upload (`ID2D1Bitmap1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes in `B, G, R, A` order with premultiplied alpha.
    pub premultiplied_bgra: Vec<u8>,
}

impl IconBitmap {
    /// Creates an `IconBitmap` from straight-alpha BGRA pixels, premultiplying RGB by A
    /// as required by Direct2D `D2D1_ALPHA_MODE_PREMULTIPLIED`.
    pub fn from_straight_bgra(width: u32, height: u32, mut bgra: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if bgra.len() != expected || width == 0 || height == 0 {
            return None;
        }
        for px in bgra.chunks_exact_mut(4) {
            let a = px[3] as u16;
            px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
        }
        Some(Self {
            width,
            height,
            premultiplied_bgra: bgra,
        })
    }

    pub fn pitch(&self) -> u32 {
        self.width * 4
    }
}

/// Simple in-memory icon bitmap cache keyed by normalized executable path.
#[derive(Debug, Default)]
pub struct IconCache {
    entries: HashMap<String, Option<IconBitmap>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Option<&IconBitmap> {
        self.entries.get(key).and_then(|opt| opt.as_ref())
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn insert(&mut self, key: String, bitmap: Option<IconBitmap>) {
        self.entries.insert(key, bitmap);
    }

    /// Ensures every requested executable key is populated via `loader` (called at most once per key).
    pub fn get_or_load<F>(&mut self, key: &str, loader: F) -> Option<&IconBitmap>
    where
        F: FnOnce(&str) -> Option<IconBitmap>,
    {
        if !self.entries.contains_key(key) {
            let loaded = loader(key);
            self.entries.insert(key.to_string(), loaded);
        }
        self.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplies_straight_bgra_pixels() {
        // 1x1 pixel: B=200, G=100, R=50, A=128 (~50% alpha)
        let bmp = IconBitmap::from_straight_bgra(1, 1, vec![200, 100, 50, 128]).expect("valid");
        assert_eq!(bmp.pitch(), 4);
        assert_eq!(bmp.premultiplied_bgra, vec![100, 50, 25, 128]);
    }

    #[test]
    fn icon_cache_invokes_loader_once_per_key() {
        let mut cache = IconCache::new();
        let mut calls = 0;
        let _ = cache.get_or_load("app.exe", |_| {
            calls += 1;
            IconBitmap::from_straight_bgra(1, 1, vec![255, 255, 255, 255])
        });
        let _ = cache.get_or_load("app.exe", |_| {
            calls += 1;
            None
        });
        assert_eq!(calls, 1);
        assert!(cache.get("app.exe").is_some());
    }
}

