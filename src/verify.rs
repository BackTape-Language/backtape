//! `bt verify`: does this file match what the source builds? The marker only says how it was built.

use crate::compile::Target;
use crate::{btb, hypo, inspect, opt};
use std::path::Path;

pub enum Verdict {
    Verified,
    Mismatch,
    CannotVerify(String),
}

/// Rebuilds `file` from its own source, or from `given` when it has none, with the settings in its
/// marker, and compares the bytes. `file_name` is the file's own name; libraries and Python modules
/// are named after it, as `bt build` names them from `-o`.
pub fn verify(file: &[u8], file_name: &str, given: Option<&str>) -> Verdict {
    use Verdict::*;
    let Some(marker) = btb::marker(file) else { return CannotVerify("no BackTape marker".into()) };
    let ours = btb::Marker::current(false, 0, "").version;
    if marker.version != ours {
        let show = |v: [u8; 3]| format!("{}.{}.{}", v[0], v[1], v[2]);
        return CannotVerify(format!("built by {}, this is {}", show(marker.version), show(ours)));
    }
    let embedded = if btb::is_btb(file) { btb::decode(file).and_then(|b| b.source) } else { btb::embedded_source(file) };
    let Some(source) = given.map(String::from).or(embedded) else {
        return CannotVerify("stripped: no source to rebuild from, give one as the second argument".into());
    };
    let Some(kind) = inspect::detect(file) else { return CannotVerify("not a program, library or .btb file".into()) };
    opt::set_level(marker.level);
    let parts = hypo::recorded(file);
    if parts != hypo::Parts::NONE && !cfg!(feature = "hypo") {
        return CannotVerify(format!("built with Hyper-O {parts}. {}", hypo::not_installed()));
    }
    match hypo::ready(parts) {
        Ok(parts) => opt::set_hypo(parts),
        Err(why) => return CannotVerify(why),
    }
    let path = Path::new(&marker.name);
    let named = |why: String| CannotVerify(format!("the source does not build here: {why}"));
    let stem = file_name.split('.').next().unwrap_or(file_name);
    let library = |target: Target| {
        let prefix = if target.windows() || target == Target::Wasm { "" } else { "lib" };
        let name = stem.strip_prefix(prefix).unwrap_or(stem).to_string();
        crate::c_library(&source, path, target, &name, file_name, marker.mirrored).map(|(bytes, _)| bytes)
    };
    let rebuilt: Result<Vec<Vec<u8>>, String> = match kind.kind {
        "btb" => crate::build_module(&source, path, Target::Vm)
            .map(|mut m| {
                m.data.extend(hypo::record(parts));
                vec![btb::encode(&m, marker.mirrored.then_some(source.as_str()), marker.level, &marker.name)]
            }),
        "program" => crate::executable(&source, path, kind.target, marker.mirrored).map(|b| vec![b]),
        "python module" => crate::python_module(&source, path, kind.target, stem, marker.mirrored).map(|b| vec![b]),
        "library" => library(kind.target).map(|b| vec![b]),
        // A wasm file is a program or a library; the bytes say which when one of them matches.
        _ => {
            let program = crate::executable(&source, path, kind.target, marker.mirrored);
            match program {
                Ok(p) if p == file => Ok(vec![p]),
                _ => library(kind.target).map(|l| vec![l]),
            }
        }
    };
    match rebuilt {
        Ok(candidates) if candidates.iter().any(|c| c == file) => Verified,
        Ok(_) => Mismatch,
        Err(why) => named(why),
    }
}
