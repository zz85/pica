//! The files that models are made of, and where they come from.

use crate::pretend;
use std::path::{Path, PathBuf};

/// One file, as it was when Pica was tested with it.
#[derive(Debug)]
pub struct File {
    /// What it's called on the disk.
    pub name: &'static str,
    /// The repository at Hugging Face, the version of it, and the path in there.
    from: (&'static str, &'static str, &'static str),
    pub size: u64,
    /// In hex.
    pub sha256: &'static str,
}

impl File {
    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(self.name)
    }

    pub fn url(&self) -> String {
        let (repository, version, path) = self.from;
        format!("https://huggingface.co/{repository}/resolve/{version}/{path}")
    }

    /// Files only get their name once they're complete, so the size is enough.
    fn is_in(&self, folder: &Path) -> bool {
        let known = self.path(folder).metadata();
        known.is_ok_and(|known| known.len() == self.size)
    }
}

/// What a model can do for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    /// Finds photos by what's in them.
    Sight,
    /// Describes a photo in a sentence.
    Captions,
    /// Finds faces, and tells people apart.
    Faces,
    /// Makes photos larger. All ways to do that are in one download, because they're small.
    Upscalers,
    /// Says how near everything in a photo is.
    Depth,
}

impl Model {
    pub const ALL: [Self; 5] = [
        Self::Sight,
        Self::Captions,
        Self::Faces,
        Self::Upscalers,
        Self::Depth,
    ];

    /// What it's called where it comes from.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sight => "SigLIP 2",
            Self::Captions => "LFM3-VL-2B",
            Self::Faces => "InsightFace",
            Self::Upscalers => "NERVE and PULSE",
            Self::Depth => "Depth Anything V2",
        }
    }

    pub fn files(self) -> impl Iterator<Item = &'static File> {
        let (first, second): (&[File], &[File]) = match self {
            Self::Sight => (std::slice::from_ref(&PHOTOS), &WORDS),
            Self::Captions => (&CAPTIONS, &[]),
            Self::Faces => (&FACES, &[]),
            Self::Upscalers => (&UPSCALERS, &[]),
            Self::Depth => (std::slice::from_ref(&DEPTH), &[]),
        };
        first.iter().chain(second)
    }

    pub fn size(self) -> u64 {
        self.files().map(|file| file.size).sum()
    }

    /// The files that aren't there yet.
    pub fn missing(self, folder: &Path) -> Vec<&'static File> {
        if pretend::is_in(folder) {
            return Vec::new();
        }
        self.files().filter(|file| !file.is_in(folder)).collect()
    }
}

/// Apache 2.0. The full numbers rather than fewer bits: of those, the smaller ones
/// take longer on a CPU, and the smallest are wrong.
const SIGLIP: (&str, &str) = (
    "onnx-community/siglip2-base-patch16-224-ONNX",
    "dedd1e35000301332db9d8d769b3c0f9d5af72ad",
);
pub(crate) const PHOTOS: File = File {
    name: "siglip2-photos.onnx",
    from: (SIGLIP.0, SIGLIP.1, "onnx/vision_model.onnx"),
    size: 371_807_752,
    sha256: "c0573e3f4140c3a7c4e9cc5912bd6b26a033b46a6a8e8af26cbea262b163bcad",
};
/// The model, and its words.
pub(crate) const WORDS: [File; 2] = [
    File {
        name: "siglip2-words.onnx",
        from: (SIGLIP.0, SIGLIP.1, "onnx/text_model_quantized.onnx"),
        size: 283_438_275,
        sha256: "3a0603d3a00c05a80a6ded4743c16aaac7b1e62cdcc7e362e7ce418659b96400",
    },
    File {
        name: "siglip2-tokens.json",
        from: (SIGLIP.0, SIGLIP.1, "tokenizer.json"),
        size: 34_363_039,
        sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
    },
];

/// LFM Open License 1.0: free for anyone who earns less than $10M a year.
const LFM: (&str, &str) = (
    "onnx-community/LFM3-VL-2B-ONNX",
    "d40cacd75af603679f80574054ab763d3ebd8f3b",
);
/// The one that sees, the one that turns tokens into numbers, the one that writes,
/// and its words. The first three are two files each, and know each other by name.
pub(crate) const CAPTIONS: [File; 7] = [
    File {
        name: "vision_encoder_q4.onnx",
        from: (LFM.0, LFM.1, "onnx/vision_encoder_q4.onnx"),
        size: 188_948,
        sha256: "c14eff5a2e8c55e678764c37369df16b0163768802c009ad6897d28c9198068b",
    },
    File {
        name: "embed_tokens_q4.onnx",
        from: (LFM.0, LFM.1, "onnx/embed_tokens_q4.onnx"),
        size: 857,
        sha256: "71de1281361bfe1ee6584f5e7c572e7df4b7ac2029090ee8077952359ba2dc5b",
    },
    File {
        name: "decoder_model_merged_q4.onnx",
        from: (LFM.0, LFM.1, "onnx/decoder_model_merged_q4.onnx"),
        size: 307_316,
        sha256: "e6c0d4eb929e0a20762cc951e2d466073fb4a18f8c7a8b70bba3b86aced58b87",
    },
    File {
        name: "lfm3-tokens.json",
        from: (LFM.0, LFM.1, "tokenizer.json"),
        size: 17_908_258,
        sha256: "a39eed58008cbcbc09e5b629b81338a654269c64cd13348aaa6090f4db75c7e7",
    },
    File {
        name: "vision_encoder_q4.onnx_data",
        from: (LFM.0, LFM.1, "onnx/vision_encoder_q4.onnx_data"),
        size: 120_553_472,
        sha256: "6cebb68e1a2e7765d5a8ff9833e6b581b594662a2ebf3e0fdc50f1f36e42ca00",
    },
    File {
        name: "embed_tokens_q4.onnx_data",
        from: (LFM.0, LFM.1, "onnx/embed_tokens_q4.onnx_data"),
        size: 167_936_000,
        sha256: "1c29fccd5b4e20d954fec6c9f8016a020c9db3ad5664d12e95adab66ba10102f",
    },
    File {
        name: "decoder_model_merged_q4.onnx_data",
        from: (LFM.0, LFM.1, "onnx/decoder_model_merged_q4.onnx_data"),
        size: 1_194_225_664,
        sha256: "7ed63d289c4642257ea928e7331b2156722199bd19b1324702b65cc07986d7ba",
    },
];

/// What InsightFace calls "buffalo_l", in the form that Immich uses. Only for research
/// that isn't commercial.
const BUFFALO: (&str, &str) = (
    "immich-app/buffalo_l",
    "d09715916a0778919a770c343533641e250b8699",
);
/// The one that finds faces, and the one that tells them apart.
pub(crate) const FACES: [File; 2] = [
    File {
        name: "insightface-finds.onnx",
        from: (BUFFALO.0, BUFFALO.1, "detection/model.onnx"),
        size: 16_923_827,
        sha256: "5838f7fe053675b1c7a08b633df49e7af5495cee0493c7dcf6697200b85b5b91",
    },
    File {
        name: "insightface-knows.onnx",
        from: (BUFFALO.0, BUFFALO.1, "recognition/model.onnx"),
        size: 174_383_860,
        sha256: "4c06341c33c2ca1f86781dab0e829f88ad5b64be9fba56e56bc9ebdefc619e43",
    },
];

/// Apache 2.0, and trained with pictures that are free for everything.
const NERVE: (&str, &str) = ("Phips/NERVE", "f61758b67f7fd14b778f4ce93fc2694d2295b3a9");
/// MIT.
const PULSE: (&str, &str) = ("Phips/PULSE", "2a9a25986ac33f92e192935116091a596878540c");
/// In the order of [`Upscaler::ALL`](crate::Upscaler::ALL).
pub(crate) const UPSCALERS: [File; 3] = [
    File {
        name: "nerve-2x.onnx",
        from: (
            NERVE.0,
            NERVE.1,
            "onnx/2x_NERVE_OTF_gan_1x3xHxW_fp32_op20.onnx",
        ),
        size: 7_145_533,
        sha256: "85a6f5d8afc1b8cd1d2513ab6f87dafc083c921e9d5a7fb948ccaa98f3c7cb38",
    },
    File {
        name: "nerve-4x.onnx",
        from: (
            NERVE.0,
            NERVE.1,
            "onnx/4x_NERVE_OTF_gan_1x3xHxW_fp32_op20.onnx",
        ),
        size: 7_228_477,
        sha256: "cb2513d504cdec4694d82c8a226609f75b684963d5f44b1a482987fa987fcdb2",
    },
    File {
        name: "pulse-2x.onnx",
        from: (PULSE.0, PULSE.1, "onnx/2x_pulse.onnx"),
        size: 1_361_094,
        sha256: "baeeb9f310aa4dfad5f3a5f7961254270ba09256d6fb49fbcb4b2b5e63c34251",
    },
];

/// Apache 2.0, which only the small one of these is. This is the one with 8 bits for each
/// number. It sees the same as the full one, and takes as long.
pub(crate) const DEPTH: File = File {
    name: "depth-anything-v2.onnx",
    from: (
        "onnx-community/depth-anything-v2-small",
        "4472b7362082ad9968fee890ca0f1e5aca36b93d",
        "onnx/model_quantized.onnx",
    ),
    size: 27_258_801,
    sha256: "fcf51f1b230362b28690bb9d1809bf0431f29cad20534e3f589bd7285547f20d",
};
