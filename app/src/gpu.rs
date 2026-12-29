//! Only the display GPU's Vulkan driver is loaded while the first window
//! opens.
//!
//! GPUI's renderer asks the Vulkan loader for every adapter, and the loader
//! loads every installed driver: Mesa ships a dozen, and two of them pull in
//! LLVM. On a laptop with Intel and NVIDIA graphics the first window was up
//! after 205 ms with all of them and 116 ms with Intel's alone (medians of
//! 8). The renderer picks the compositor's GPU anyway and keeps one Vulkan
//! instance for all windows, so the restriction is lifted once the first
//! window is up: programs started from Hubert see the environment
//! unchanged.
//!
//! Not avoidable from here: Mesa's Intel driver opens every GPU's render
//! node before it checks the vendor, which wakes a suspended discrete GPU
//! (1.8 s; `vulkaninfo` pays the same).

use std::path::Path;

const SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
/// Any of these set means someone chose the drivers already.
const CHOSEN: [&str; 4] = ["VK_DRIVER_FILES", "VK_ICD_FILENAMES", SELECT, "GPUI_DEVICE_ID"];

/// The Vulkan driver manifests (globs over their file names) for a kernel
/// DRM driver.
fn vulkan_drivers(kernel: &str) -> Option<&'static str> {
    Some(match kernel {
        "i915" | "xe" => "*intel*",
        "amdgpu" | "radeon" => "*radeon*",
        "nouveau" => "*nouveau*",
        "nvidia" | "nvidia-drm" => "*nvidia*",
        // Without 3D in the VM, lavapipe draws.
        "virtio_gpu" => "*virtio*,*lvp*",
        "msm" => "*freedreno*",
        "panfrost" | "panthor" => "*panfrost*",
        "asahi" => "*asahi*",
        "v3d" | "vc4" => "*broadcom*",
        "powervr" => "*powervr*",
        _ => return None,
    })
}

/// The kernel driver of the GPU the firmware showed the console on, else of
/// the first GPU with a known driver.
fn display_driver(drm: &Path) -> Option<String> {
    let mut cards: Vec<_> = std::fs::read_dir(drm)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("card") && !n.contains('-')))
        .collect();
    cards.sort();
    let driver = |card: &Path| {
        let link = std::fs::read_link(card.join("device/driver")).ok()?;
        Some(link.file_name()?.to_str()?.to_string())
    };
    let boot_vga = |card: &Path| std::fs::read_to_string(card.join("device/boot_vga")).is_ok_and(|s| s.trim() == "1");
    cards
        .iter()
        .find(|c| boot_vga(c))
        .and_then(|c| driver(c))
        .or_else(|| cards.iter().filter_map(|c| driver(c)).find(|d| vulkan_drivers(d).is_some()))
}

/// Restricts the Vulkan loader. Call first thing in `main`, before any
/// thread starts.
pub fn restrict() {
    if CHOSEN.iter().any(|v| std::env::var_os(v).is_some()) {
        return;
    }
    let Some(globs) = display_driver(Path::new("/sys/class/drm")).and_then(|d| vulkan_drivers(&d)) else { return };
    // SAFETY: no other thread exists yet.
    unsafe { std::env::set_var(SELECT, globs) };
    RESTRICTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

static RESTRICTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lifts the restriction once the renderer has its Vulkan instance.
pub fn release() {
    if RESTRICTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        // SAFETY: glibc's unsetenv takes the environment lock and frees
        // nothing a concurrent getenv could still read; Rust's own
        // environment access takes the same lock as remove_var.
        unsafe { std::env::remove_var(SELECT) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_gpu_decides() {
        let d = std::env::temp_dir().join(format!("hubert-gpu-{}", std::process::id()));
        let card = |n: &str, driver: &str, boot: Option<&str>| {
            let dev = d.join(format!("dev-{n}"));
            std::fs::create_dir_all(d.join("drivers").join(driver)).unwrap();
            std::fs::create_dir_all(&dev).unwrap();
            std::os::unix::fs::symlink(d.join("drivers").join(driver), dev.join("driver")).unwrap();
            if let Some(b) = boot {
                std::fs::write(dev.join("boot_vga"), b).unwrap();
            }
            std::fs::create_dir_all(d.join("drm").join(n)).unwrap();
            std::os::unix::fs::symlink(&dev, d.join("drm").join(n).join("device")).unwrap();
        };
        card("card0", "nouveau", Some("0\n"));
        card("card1", "i915", Some("1\n"));
        std::fs::create_dir_all(d.join("drm/card1-eDP-1")).unwrap();
        assert_eq!(display_driver(&d.join("drm")).as_deref(), Some("i915"));
        assert_eq!(vulkan_drivers("i915"), Some("*intel*"));
        assert_eq!(vulkan_drivers("bochs-drm"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
