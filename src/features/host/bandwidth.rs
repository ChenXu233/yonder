//! Keep bandwidth history under this profile's cache directory.
use farwing_client_core::media::publish::bandwidth::History;
use std::sync::LazyLock;

pub(crate) static HISTORY: LazyLock<History> = LazyLock::new(|| {
    History::new(|| {
        Some(
            crate::product::local_data_dir()
                .ok()?
                .join("cache")
                .join("bandwidth.json"),
        )
    })
});
