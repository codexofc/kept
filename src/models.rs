//! The models known to work, with what the code cannot read from their files:
//! languages, size, and the prefixes some of them expect on queries and documents.

use crate::install::Download;

/// Prefixes an embedder expects, when it was trained with them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompts {
    pub query: String,
    pub document: String,
}

pub struct KnownModel {
    pub repo: &'static str,
    pub alias: &'static str,
    pub family: &'static str,
    pub languages: &'static str,
    pub window: usize,
    pub params_m: usize,
    pub download_mb: usize,
    pub license: &'static str,
    pub prompts: Option<(&'static str, &'static str)>,
    pub note: &'static str,
    pub files: &'static [Download],
}

pub const KNOWN: [KnownModel; 7] = [
    KnownModel {
        repo: "codexofc/kept-embedding-v1",
        alias: "kept",
        family: "ModernBERT",
        languages: "en, fr",
        window: 512,
        params_m: 150,
        download_mb: 157,
        license: "Apache-2.0",
        prompts: None,
        note: "default: made for notes, in one language or several; the only one that finds terms",
        files: KEPT,
    },
    KnownModel {
        repo: "ibm-granite/granite-embedding-278m-multilingual",
        alias: "granite-multilingual",
        family: "XLM-RoBERTa",
        languages: "100+",
        window: 512,
        params_m: 278,
        download_mb: 224,
        license: "Apache-2.0",
        prompts: None,
        note: "the default until 0.7: notes in several languages, or a mix",
        files: GRANITE,
    },
    KnownModel {
        repo: "intfloat/multilingual-e5-small",
        alias: "e5-small",
        family: "BERT (MiniLM)",
        languages: "100+",
        window: 512,
        params_m: 118,
        download_mb: 475,
        license: "MIT",
        prompts: Some(("query: ", "passage: ")),
        note: "the small multilingual option, 384 dimensions",
        files: E5_SMALL,
    },
    KnownModel {
        repo: "intfloat/multilingual-e5-base",
        alias: "e5-base",
        family: "XLM-RoBERTa",
        languages: "100+",
        window: 512,
        params_m: 278,
        download_mb: 1115,
        license: "MIT",
        prompts: Some(("query: ", "passage: ")),
        note: "multilingual, mean pooling, query and passage prefixes",
        files: E5_BASE,
    },
    KnownModel {
        repo: "intfloat/multilingual-e5-large",
        alias: "e5-large",
        family: "XLM-RoBERTa large",
        languages: "100+",
        window: 512,
        params_m: 560,
        download_mb: 2241,
        license: "MIT",
        prompts: Some(("query: ", "passage: ")),
        note: "multilingual, 1024 dimensions, the heaviest choice",
        files: E5_LARGE,
    },
    KnownModel {
        repo: "ibm-granite/granite-embedding-97m-multilingual-r2",
        alias: "granite-multilingual-r2",
        family: "ModernBERT",
        languages: "100+",
        window: 32768,
        params_m: 97,
        download_mb: 415,
        license: "Apache-2.0",
        prompts: None,
        note: "multilingual, whole notes in one vector, the lightest ModernBERT",
        files: GRANITE_R2,
    },
    KnownModel {
        repo: "Alibaba-NLP/gte-modernbert-base",
        alias: "gte-modernbert",
        family: "ModernBERT",
        languages: "English",
        window: 8192,
        params_m: 149,
        download_mb: 600,
        license: "Apache-2.0",
        prompts: None,
        note: "English, long context, strong on public retrieval benchmarks",
        files: GTE,
    },
];

const GRANITE: &[Download] = &[
    Download {
        url: "https://huggingface.co/ibm-granite/granite-embedding-278m-multilingual/resolve/a9cb5338491faf32b73dd17b714a31821c021bbf/config.json",
        file: "config.json",
        sha256: "1a0e6b783e85be5265ab4fa3a92b79c0d5fd733617fe3d3264411cf3e5d13c8e",
    },
    Download {
        url: "https://huggingface.co/ibm-granite/granite-embedding-278m-multilingual/resolve/a9cb5338491faf32b73dd17b714a31821c021bbf/1_Pooling/config.json",
        file: "1_Pooling/config.json",
        sha256: "d81961da36b56f4a1abfbf59a2469e1c49efa04b94a876908c48780894b0b307",
    },
    Download {
        url:
            "https://huggingface.co/ibm-granite/granite-embedding-278m-multilingual/resolve/a9cb5338491faf32b73dd17b714a31821c021bbf/sentence_bert_config.json",
        file: "sentence_bert_config.json",
        sha256: "ed20daeb5b882c3e1f116ce7b3d53e6643d11063aa9baaa31f5ae91770cfad8f",
    },
    Download {
        url: "https://huggingface.co/ibm-granite/granite-embedding-278m-multilingual/resolve/a9cb5338491faf32b73dd17b714a31821c021bbf/sentencepiece.bpe.model",
        file: "sentencepiece.bpe.model",
        sha256: "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865",
    },
    Download {
        url: "https://github.com/codexofc/kept/releases/download/models-1/granite-278m-w8.onnx",
        file: "model.onnx",
        sha256: "b2a5133ddcea23749fc08f2deba37b805781bfaa3d1e2ded14347c05813bbfe3",
    },
    Download {
        url: "https://github.com/codexofc/kept/releases/download/models-1/granite-278m-w8.onnx.data",
        file: "model.onnx.data",
        sha256: "b1b48431a443fccbda6d5a62ac49e15b3019fc105bb4a4f6af42c8e5adcebd7e",
    },
];
const E5_SMALL: &[Download] = &[
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/config.json",
        file: "config.json",
        sha256: "69137736cab8b8903a07fe8afaafdda25aac55415a12a55d1bffa9f581abf959",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/1_Pooling/config.json",
        file: "1_Pooling/config.json",
        sha256: "987f7a67a38fa564c849bb5d277c52ab9088a84368fc0be31a354125aebb12a0",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/sentence_bert_config.json",
        file: "sentence_bert_config.json",
        sha256: "948201d8329907aae938fa62f9ceeed53f5694dacc2b87b9f3b78b37ee986529",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/sentencepiece.bpe.model",
        file: "sentencepiece.bpe.model",
        sha256: "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/onnx/model.onnx",
        file: "model.onnx",
        sha256: "ca456c06b3a9505ddfd9131408916dd79290368331e7d76bb621f1cba6bc8665",
    },
];
const E5_BASE: &[Download] = &[
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-base/resolve/d128750597153bb5987e10b1c3493a34e5a4502a/config.json",
        file: "config.json",
        sha256: "9dab198f24c8c0879e481cf7822005d5ecbceedbacb390ffafa594e28d31bac4",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-base/resolve/d128750597153bb5987e10b1c3493a34e5a4502a/1_Pooling/config.json",
        file: "1_Pooling/config.json",
        sha256: "f586ab6c734af7b8d14d898bfa7faa886f23b46f86dd1730514309893af13d75",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-base/resolve/d128750597153bb5987e10b1c3493a34e5a4502a/sentence_bert_config.json",
        file: "sentence_bert_config.json",
        sha256: "948201d8329907aae938fa62f9ceeed53f5694dacc2b87b9f3b78b37ee986529",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-base/resolve/d128750597153bb5987e10b1c3493a34e5a4502a/sentencepiece.bpe.model",
        file: "sentencepiece.bpe.model",
        sha256: "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-base/resolve/d128750597153bb5987e10b1c3493a34e5a4502a/onnx/model.onnx",
        file: "model.onnx",
        sha256: "84a4d426f7e87a6bf5bf195f0bae2c4a7d15f675b23ca96f42fab8326d7a77aa",
    },
];
const E5_LARGE: &[Download] = &[
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/config.json",
        file: "config.json",
        sha256: "e42d98d0c211928d788467aa951000391017f647c76ca8ce2ef6dd8d0c9ce5ca",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/1_Pooling/config.json",
        file: "1_Pooling/config.json",
        sha256: "56c469dba9e31869bb7dfceb9b3d76ac06549d1ba869509d8eb4e8aeb31d62d1",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/sentence_bert_config.json",
        file: "sentence_bert_config.json",
        sha256: "948201d8329907aae938fa62f9ceeed53f5694dacc2b87b9f3b78b37ee986529",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/sentencepiece.bpe.model",
        file: "sentencepiece.bpe.model",
        sha256: "cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/onnx/model.onnx",
        file: "model.onnx",
        sha256: "bb5a52503a3ef35247f5b5ae6c473aaae60505dd3ffaef56d7b69e2f84683c05",
    },
    Download {
        url: "https://huggingface.co/intfloat/multilingual-e5-large/resolve/3d7cfbdacd47fdda877c5cd8a79fbcc4f2a574f3/onnx/model.onnx_data",
        file: "model.onnx_data",
        sha256: "0cf1883fee81c63819a44e2ba0efa51d4043d9759685a4ebebbde97e0623d15c",
    },
];
const GRANITE_R2: &[Download] = &[
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/config.json", file: "config.json", sha256: "de948b0bdc6f356afad7a84b276d8dd7e7fe10fb9add1bb5e610621c28e41ebc" },
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/1_Pooling/config.json", file: "1_Pooling/config.json", sha256: "8bc5c9a40814fcf48d2fbe7cfeff4bee6736c3c2a823ba0ce098985c59d12ab7" },
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/sentence_bert_config.json", file: "sentence_bert_config.json", sha256: "967ef958285e4a7a37d8ff1832473d967edd913b4e48572f31c3d3ea361d5327" },
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/config_sentence_transformers.json", file: "config_sentence_transformers.json", sha256: "93a59cbc7d82a47a7148719d9b21c0f2f111121e495b3918143184f4cd0ea25e" },
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/tokenizer.json", file: "tokenizer.json", sha256: "4f2842d568e2724370aec203652a42ac783c7937f8347a1a2cc7506d71f1582f" },
    Download { url: "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883/onnx/model.onnx", file: "model.onnx", sha256: "68e592b160673d30250824c1116bc6ab33f70efb22b97c9e1d7ce1e69c1c9d70" },
];
const GTE: &[Download] = &[
    Download {
        url: "https://huggingface.co/Alibaba-NLP/gte-modernbert-base/resolve/e7f32e3c00f91d699e8c43b53106206bcc72bb22/config.json",
        file: "config.json",
        sha256: "8ba54dc3d35d7194f5178a4194b649f146753e02dabd22bdca5c5cbac15069ed",
    },
    Download {
        url: "https://huggingface.co/Alibaba-NLP/gte-modernbert-base/resolve/e7f32e3c00f91d699e8c43b53106206bcc72bb22/1_Pooling/config.json",
        file: "1_Pooling/config.json",
        sha256: "4bf279dd9204db673304cab6e7db8448f427412a0d87f04c3e19f1de55dd98cd",
    },
    Download {
        url: "https://huggingface.co/Alibaba-NLP/gte-modernbert-base/resolve/e7f32e3c00f91d699e8c43b53106206bcc72bb22/config_sentence_transformers.json",
        file: "config_sentence_transformers.json",
        sha256: "f6bbc7812d09c4ae1cba610fbdad3aea0ca9b3b8affe5a130d31709bdbc94e99",
    },
    Download {
        url: "https://huggingface.co/Alibaba-NLP/gte-modernbert-base/resolve/e7f32e3c00f91d699e8c43b53106206bcc72bb22/tokenizer.json",
        file: "tokenizer.json",
        sha256: "6c8aaa9a542084f2457eab775d4eeb51f92a70c0fd9de28d5edb0ddec3c08d30",
    },
    Download {
        url: "https://huggingface.co/Alibaba-NLP/gte-modernbert-base/resolve/e7f32e3c00f91d699e8c43b53106206bcc72bb22/onnx/model.onnx",
        file: "model.onnx",
        sha256: "947f31df7effaeec4edb57c50e4ed7e0f2034d9336063f92615b92e3e0d24d78",
    },
];
/// What reads the notes and what reads the questions, in the directory of
/// `kept-embedding-v1`: two graphs over the weights of `model.onnx.data`.
pub const NOTES: &str = "notes.onnx";
pub const QUESTIONS: &str = "questions.onnx";

/// The one place that says which `kept-embedding-v1` this is: a revision, and the hash of
/// each of its files. TODO before a release: the repository is not public yet, so the
/// revision is still to come. The hashes are those of its files.
macro_rules! kept {
    ($file:literal) => {
        concat!("https://huggingface.co/codexofc/kept-embedding-v1/resolve/", "6254bc64131d38ec2b12cbfee5209c900b28a01d", "/", $file)
    };
}
const KEPT: &[Download] = &[
    Download { url: kept!("notes.onnx"), file: "notes.onnx", sha256: "d9f23e33a46819f2e288c76edff8c14c18be42b2e1286ff5f0af5d19689159e1" },
    Download { url: kept!("questions.onnx"), file: "questions.onnx", sha256: "86f2c0ea3f93953e54cce7dac224761458d4d6c7c9e0429915681a0dc352a592" },
    Download { url: kept!("model.onnx.data"), file: "model.onnx.data", sha256: "31ded48749900053c0ce18fcf95aabc30aa9c7250e234cc0a37ca77bef9dbd4c" },
    Download { url: kept!("tokenizer.json"), file: "tokenizer.json", sha256: "f34b44a6dc8a0eef651bfa10e8325057530152606a69d9c3b6ae02efb1558f0a" },
];

/// The known model behind an alias, a repository name, or a directory name.
pub fn find(name: &str) -> Option<&'static KnownModel> {
    let name = name.trim_end_matches('/');
    let last = name.rsplit('/').next().unwrap_or(name);
    KNOWN.iter().find(|m| m.alias == name || m.repo == name || m.repo.rsplit('/').next() == Some(last))
}

/// The graph that reads the notes; its weights sit next to it, in `model.onnx.data`.
pub fn weights(dir: &std::path::Path) -> std::path::PathBuf {
    let ours = dir.join(NOTES);
    if ours.exists() {
        return ours;
    }
    dir.join("model.onnx")
}

/// Prefixes for a model directory: the known table first, then the
/// `config_sentence_transformers.json` prompts shipped with the model.
pub fn prompts_for(dir: &std::path::Path) -> Prompts {
    if let Some(m) = dir.file_name().and_then(|n| n.to_str()).and_then(find) {
        if let Some((q, d)) = m.prompts {
            return Prompts { query: q.to_string(), document: d.to_string() };
        }
    }
    let Ok(raw) = std::fs::read_to_string(dir.join("config_sentence_transformers.json")) else { return Prompts::default() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return Prompts::default() };
    let p = &v["prompts"];
    let pick = |keys: &[&str]| keys.iter().find_map(|k| p[k].as_str().map(str::to_string)).unwrap_or_default();
    Prompts { query: pick(&["query", "search_query"]), document: pick(&["passage", "document", "search_document"]) }
}
