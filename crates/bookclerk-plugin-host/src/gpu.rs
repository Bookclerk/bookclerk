//! Finding this node's graphics card for a plugin's jail.
//!
//! A guest never names a device file. The host looks for the card itself,
//! checks that each file is the character device the driver registered, and
//! puts only those into the jail policy (`docs/adr/plugin-gpu-access.md`). Only
//! NVIDIA's driver on Linux is known here; every other node has no card as far
//! as a plugin is concerned.
//!
//! The text read here comes from the kernel (`/proc/devices` and the driver's
//! `/proc/driver/nvidia` tree), not from a guest or the network. It is still
//! parsed strictly, by functions over a string, and a file that does not
//! match what was parsed is left out.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bookclerk_sandbox::GpuAccess;

use crate::consent::PluginGrant;
use crate::DiscoveredPlugin;

/// Major device number NVIDIA's driver registers for its control device and
/// its cards.
const NVIDIA_MAJOR: u32 = 195;

/// Minor device number of `/dev/nvidiactl`.
const CONTROL_MINOR: u32 = 255;

/// Lowest minor number that is not a card: 254 is the mode-setting device and
/// 255 the control device.
const FIRST_RESERVED_MINOR: u32 = 254;

/// Minor device number of `/dev/nvidia-uvm`. Minor 1 is the tools device,
/// which is never granted.
const UVM_MINOR: u32 = 0;

/// Most cards one node is searched for.
const MAX_CARDS: usize = 16;

/// Longest text file read while searching, in bytes. The kernel's files are
/// a few hundred bytes; `/proc/devices` is a few kilobytes.
const MAX_PROC_FILE_BYTES: u64 = 64 * 1024;

/// Folders a Vulkan driver file for NVIDIA's driver is installed in, in the
/// order they are tried.
const VULKAN_DRIVER_FILES: &[&str] = &[
    "/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json",
    "/usr/share/vulkan/icd.d/nvidia_icd.aarch64.json",
    "/usr/share/vulkan/icd.d/nvidia_icd.json",
    "/etc/vulkan/icd.d/nvidia_icd.json",
];

/// Whether this node's operator lets plugins have the graphics card.
///
/// False until the node's runtime document has been read, so a guest started
/// before then gets no card. Enrollment and every heartbeat set it.
static NODE_ALLOWS: AtomicBool = AtomicBool::new(false);

/// Records the node's switch for graphics cards in plugin jails.
///
/// # Arguments
///
/// * `allowed` - the node runtime document's `gpu` value.
pub fn set_node_allows(allowed: bool) {
    NODE_ALLOWS.store(allowed, Ordering::Relaxed);
}

/// Whether the node's switch lets a plugin's jail hold the graphics card.
#[must_use]
pub fn node_allows() -> bool {
    NODE_ALLOWS.load(Ordering::Relaxed)
}

/// A character device's number, as the kernel registers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceNumber {
    /// Driver the device belongs to.
    pub major: u32,
    /// Which of that driver's devices it is.
    pub minor: u32,
}

impl DeviceNumber {
    /// Splits a Linux `st_rdev` value into its two numbers.
    ///
    /// # Arguments
    ///
    /// * `rdev` - the value `stat` reports for a device file.
    #[must_use]
    pub fn from_rdev(rdev: u64) -> Self {
        let major = ((rdev >> 32) & 0xffff_f000) | ((rdev >> 8) & 0x0000_0fff);
        let minor = ((rdev >> 12) & 0xffff_ff00) | (rdev & 0x0000_00ff);
        Self {
            // Both are masked to 32 bits above.
            major: u32::try_from(major).unwrap_or(u32::MAX),
            minor: u32::try_from(minor).unwrap_or(u32::MAX),
        }
    }
}

/// One card the driver lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuCard {
    /// The card's name as the driver reports it, such as
    /// `NVIDIA GeForce RTX 4060`. Empty when the driver gave none.
    pub model: String,
    /// The card's device file, `/dev/nvidia<minor>`.
    pub device: PathBuf,
}

/// The graphics cards of this node that a plugin's jail could be given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeGpu {
    /// The driver's control device, `/dev/nvidiactl`.
    pub control: PathBuf,
    /// Every card found, at least one.
    pub cards: Vec<GpuCard>,
    /// The driver's memory device, `/dev/nvidia-uvm`, which CUDA needs and
    /// Vulkan does not. `None` when it is missing or is not the device
    /// `/proc/devices` names.
    pub uvm: Option<PathBuf>,
}

impl NodeGpu {
    /// The cards' names for the node's status, joined with commas and at
    /// most 200 characters long. A card the driver gave no name is listed
    /// as `NVIDIA`.
    #[must_use]
    pub fn model_names(&self) -> String {
        let names: Vec<&str> = self
            .cards
            .iter()
            .map(|card| match card.model.as_str() {
                "" => "NVIDIA",
                model => model,
            })
            .collect();
        names.join(", ").chars().take(200).collect()
    }

    /// The jail grant for these cards.
    ///
    /// The driver's listening socket is asked for only with the memory
    /// device, because only CUDA uses either.
    #[must_use]
    pub fn access(&self) -> GpuAccess {
        let mut devices = vec![self.control.clone()];
        devices.extend(self.cards.iter().map(|card| card.device.clone()));
        devices.extend(self.uvm.clone());
        GpuAccess {
            devices,
            listen_socket: self.uvm.is_some(),
        }
    }
}

/// Reads the major number of NVIDIA's memory device from `/proc/devices`.
///
/// The number is given out when the module loads and differs between boots.
///
/// # Arguments
///
/// * `proc_devices` - the text of `/proc/devices`.
///
/// # Returns
///
/// The major number of the character device named `nvidia-uvm`, or `None`
/// when the module is not loaded.
#[must_use]
pub fn uvm_major(proc_devices: &str) -> Option<u32> {
    let mut lines = proc_devices.lines();
    lines.find(|line| line.trim() == "Character devices:")?;
    for line in lines {
        let mut fields = line.split_whitespace();
        let Some(major) = fields.next() else {
            // The character list ends at the blank line before the block
            // devices.
            return None;
        };
        if fields.next() == Some("nvidia-uvm") && fields.next().is_none() {
            return major.parse().ok();
        }
    }
    None
}

/// What one card's `information` file under `/proc/driver/nvidia/gpus` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardInformation {
    /// The card's name. Empty when the file has no `Model:` line.
    pub model: String,
    /// Minor number of the card's device file.
    pub minor: u32,
}

/// Parses a card's `information` file.
///
/// # Arguments
///
/// * `information` - the text of
///   `/proc/driver/nvidia/gpus/<address>/information`.
///
/// # Returns
///
/// `None` when the file has no usable `Device Minor:` line or says the
/// driver excluded the card.
#[must_use]
pub fn card_information(information: &str) -> Option<CardInformation> {
    let mut model = String::new();
    let mut minor = None;
    for line in information.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Model" => {
                model = value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect();
            }
            "Device Minor" => {
                minor = value
                    .parse::<u32>()
                    .ok()
                    .filter(|minor| *minor < FIRST_RESERVED_MINOR);
            }
            "GPU Excluded" if value.eq_ignore_ascii_case("yes") => return None,
            _ => {}
        }
    }
    Some(CardInformation {
        model,
        minor: minor?,
    })
}

/// Reads a small text file the kernel serves, refusing one that is too long.
fn read_proc_text(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_PROC_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (u64::try_from(text.len()).ok()? <= MAX_PROC_FILE_BYTES).then_some(text)
}

/// Searches for NVIDIA cards under the given roots.
///
/// # Arguments
///
/// * `proc_root` - the `proc` filesystem, `/proc` on a real node.
/// * `dev_root` - the device folder, `/dev` on a real node.
/// * `device_number` - the number of the character device at a path, or
///   `None` when the path is anything else. It must not follow a symbolic
///   link.
///
/// # Returns
///
/// `None` when the control device or every card is missing or is not the
/// device the driver registered.
fn find_under(
    proc_root: &Path,
    dev_root: &Path,
    device_number: impl Fn(&Path) -> Option<DeviceNumber>,
) -> Option<NodeGpu> {
    let is_device = |path: &Path, major: u32, minor: u32| {
        device_number(path) == Some(DeviceNumber { major, minor })
    };
    let control = dev_root.join("nvidiactl");
    if !is_device(&control, NVIDIA_MAJOR, CONTROL_MINOR) {
        return None;
    }
    // A folder lists its entries in no fixed order, so the cards are taken
    // by bus address: the same ones are found, and named, on every look.
    let mut folders: Vec<PathBuf> = std::fs::read_dir(proc_root.join("driver/nvidia/gpus"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    let mut found: Vec<CardInformation> = folders
        .into_iter()
        .take(MAX_CARDS)
        .filter_map(|folder| read_proc_text(&folder.join("information")))
        .filter_map(|text| card_information(&text))
        .collect();
    found.sort_by_key(|card| card.minor);
    found.dedup_by_key(|card| card.minor);
    let cards: Vec<GpuCard> = found
        .into_iter()
        .filter_map(|card| {
            let device = dev_root.join(format!("nvidia{}", card.minor));
            is_device(&device, NVIDIA_MAJOR, card.minor).then_some(GpuCard {
                model: card.model,
                device,
            })
        })
        .collect();
    if cards.is_empty() {
        return None;
    }
    let uvm = read_proc_text(&proc_root.join("devices"))
        .and_then(|text| uvm_major(&text))
        .map(|major| (major, dev_root.join("nvidia-uvm")))
        .filter(|(major, path)| is_device(path, *major, UVM_MINOR))
        .map(|(_, path)| path);
    Some(NodeGpu {
        control,
        cards,
        uvm,
    })
}

/// The number of the character device at `path`, without following a
/// symbolic link.
#[cfg(target_os = "linux")]
fn character_device_number(path: &Path) -> Option<DeviceNumber> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let metadata = std::fs::symlink_metadata(path).ok()?;
    metadata
        .file_type()
        .is_char_device()
        .then(|| DeviceNumber::from_rdev(metadata.rdev()))
}

/// No path is a graphics card's device file on a system other than Linux,
/// so the search finds no card there.
#[cfg(not(target_os = "linux"))]
fn character_device_number(_path: &Path) -> Option<DeviceNumber> {
    None
}

/// The graphics cards of this node that a plugin's jail could be given.
///
/// Looks afresh on every call: a card can leave a node, and a driver can be
/// loaded after the host started.
///
/// # Returns
///
/// `None` on a node with no NVIDIA card whose driver is loaded and whose
/// device files already exist, and on every system but Linux. The host never
/// creates a device file: a guest that found none would have the driver run
/// its set-user-id helper, which a jail does not allow.
#[must_use]
pub fn find() -> Option<NodeGpu> {
    find_under(
        Path::new("/proc"),
        Path::new("/dev"),
        character_device_number,
    )
}

/// The jail grant for a plugin, or `None` when it gets no graphics card.
///
/// # Arguments
///
/// * `plugin` - the plugin about to be spawned.
/// * `grant` - what the operator approved for it, if anything.
///
/// # Returns
///
/// The device files and the driver socket for a plugin whose manifest asks
/// for a card and that is allowed one
/// ([`crate::consent::gpu_allowed`]), on a node whose switch is on and
/// that has a card.
#[must_use]
pub(crate) fn access_for(
    plugin: &DiscoveredPlugin,
    grant: Option<&PluginGrant>,
) -> Option<GpuAccess> {
    decide(
        node_allows(),
        crate::consent::gpu_allowed(plugin, grant),
        find,
    )
}

/// The grant for one spawn, from the three things it depends on.
///
/// # Arguments
///
/// * `node_on` - the node's switch.
/// * `allowed` - whether the plugin asks for a card and may have one.
/// * `search` - looks for the node's cards; not run unless both are true.
fn decide(
    node_on: bool,
    allowed: bool,
    search: impl FnOnce() -> Option<NodeGpu>,
) -> Option<GpuAccess> {
    if !node_on || !allowed {
        return None;
    }
    search().map(|gpu| gpu.access())
}

/// Environment variables for a guest whose jail holds a graphics card.
///
/// The caches go under `.cache` in the guest's own data folder, which it
/// can already write and which the host empties when the guest is over
/// its disk grant. The Vulkan loader is pointed at the card's own driver file, so a
/// software renderer installed on the node is never offered, and implicit
/// layers are turned off, so nothing else on the node is loaded into the
/// guest.
///
/// # Arguments
///
/// * `data` - the guest's private state folder, its `HOME`.
#[must_use]
pub(crate) fn guest_env(data: &Path) -> Vec<(&'static str, OsString)> {
    guest_env_with(data, vulkan_driver_file().as_deref())
}

/// NVIDIA's Vulkan driver file on this node, if one is installed.
///
/// The guest's Vulkan loader is pointed at it and its jail may read it.
#[must_use]
pub(crate) fn vulkan_driver_file() -> Option<PathBuf> {
    let known: Vec<&Path> = VULKAN_DRIVER_FILES.iter().map(Path::new).collect();
    first_file(&known)
}

/// Files a jail may read because it holds a graphics card.
///
/// That is the Vulkan driver file its loader is pointed at: where the
/// driver installs it under `/etc`, the jail's system paths do not cover
/// it. A jail with no card gets nothing.
#[must_use]
pub(crate) fn jail_reads(access: Option<&GpuAccess>) -> Vec<PathBuf> {
    jail_reads_with(access, vulkan_driver_file)
}

/// [`jail_reads`] with the search for the driver file given by the caller.
fn jail_reads_with(
    access: Option<&GpuAccess>,
    driver_file: impl FnOnce() -> Option<PathBuf>,
) -> Vec<PathBuf> {
    access.and_then(|_| driver_file()).into_iter().collect()
}

/// The first of `files` that is a file.
fn first_file(files: &[&Path]) -> Option<PathBuf> {
    files
        .iter()
        .find(|path| path.is_file())
        .map(|path| path.to_path_buf())
}

/// [`guest_env`] with the Vulkan driver file given by the caller.
///
/// # Arguments
///
/// * `data` - the guest's private state folder, its `HOME`.
/// * `driver_file` - NVIDIA's Vulkan driver file, when the node has one.
fn guest_env_with(data: &Path, driver_file: Option<&Path>) -> Vec<(&'static str, OsString)> {
    // The folder the host empties when a guest outgrows its disk grant:
    // everything kept here can be made again.
    let cache = data.join(crate::jail::DISPOSABLE_CACHE_DIR);
    let mut env = vec![
        ("CUDA_CACHE_PATH", cache.join("cuda").into_os_string()),
        ("XDG_CACHE_HOME", cache.into_os_string()),
        ("VK_LOADER_LAYERS_DISABLE", OsString::from("~implicit~")),
    ];
    if let Some(driver_file) = driver_file {
        env.push(("VK_DRIVER_FILES", driver_file.as_os_str().to_os_string()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/proc/devices` from a node with NVIDIA's driver loaded.
    const PROC_DEVICES: &str = "Character devices:\n  1 mem\n  4 /dev/vc/0\n195 nvidia\n195 nvidiactl\n226 drm\n510 nvidia-uvm\n\nBlock devices:\n  8 sd\n259 blkext\n";

    /// A card's `information` file as driver 620 writes it.
    const INFORMATION: &str = "Model: \t\t NVIDIA GeForce RTX 4060\nIRQ:   \t\t 120\nGPU UUID: \t GPU-00000000-0000-0000-0000-000000000000\nVideo BIOS: \t 95.07.36.00.b2\nBus Type: \t PCIe\nDMA Size: \t 47 bits\nDMA Mask: \t 0x7fffffffffff\nBus Location: \t 0000:01:00.0\nDevice Minor: \t 0\nGPU Excluded:\t No\n";

    #[test]
    fn the_memory_device_major_is_read_from_the_character_list_only() {
        assert_eq!(uvm_major(PROC_DEVICES), Some(510));
        assert_eq!(uvm_major("Character devices:\n195 nvidia\n"), None);
        assert_eq!(uvm_major(""), None);
        // A block device of that name is not the driver's device.
        assert_eq!(
            uvm_major("Character devices:\n  1 mem\n\nBlock devices:\n510 nvidia-uvm\n"),
            None
        );
        // The tools device and longer lines are other devices.
        assert_eq!(
            uvm_major("Character devices:\n510 nvidia-uvm-tools\n511 nvidia-uvm extra\n"),
            None
        );
        assert_eq!(uvm_major("Character devices:\nmany nvidia-uvm\n"), None);
    }

    #[test]
    fn a_card_is_known_by_its_minor_number() {
        assert_eq!(
            card_information(INFORMATION),
            Some(CardInformation {
                model: "NVIDIA GeForce RTX 4060".to_string(),
                minor: 0,
            })
        );
        assert_eq!(
            card_information("no colon here\nDevice Minor: 3\n"),
            Some(CardInformation {
                model: String::new(),
                minor: 3,
            })
        );
        assert_eq!(card_information("Model: card\n"), None);
        assert_eq!(card_information("Device Minor: -1\n"), None);
        // 254 and 255 are the driver's own devices, never a card.
        assert_eq!(card_information("Device Minor: 254\n"), None);
        assert_eq!(card_information("Device Minor: 255\n"), None);
        assert_eq!(
            card_information("Device Minor: 0\nGPU Excluded: Yes\n"),
            None
        );
        let long = format!("Model: {}\u{7}\nDevice Minor: 1\n", "x".repeat(400));
        assert_eq!(card_information(&long).map(|c| c.model.len()), Some(128));
    }

    #[test]
    fn a_device_number_splits_as_the_kernel_packs_it() {
        // makedev(195, 255) and makedev(510, 0) as glibc packs them.
        assert_eq!(
            DeviceNumber::from_rdev((195 << 8) | 255),
            DeviceNumber {
                major: 195,
                minor: 255
            }
        );
        assert_eq!(
            DeviceNumber::from_rdev(510 << 8),
            DeviceNumber {
                major: 510,
                minor: 0
            }
        );
        // A minor above 255 keeps its high bits apart from the major.
        assert_eq!(
            DeviceNumber::from_rdev((1 << 20) | (7 << 8) | 2),
            DeviceNumber {
                major: 7,
                minor: 258
            }
        );
    }

    /// Writes a pretend `/proc` and `/dev` and returns their folder.
    fn node(cards: &[(&str, &str)], devices: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("tempdir");
        let proc_root = root.path().join("proc");
        for (address, information) in cards {
            // A card's folder is named by its bus address, whose colons
            // Windows refuses in a file name; the search reads the folder's
            // contents and never its name.
            let dir = proc_root
                .join("driver/nvidia/gpus")
                .join(address.replace(':', "-"));
            std::fs::create_dir_all(&dir).expect("card dir");
            std::fs::write(dir.join("information"), information).expect("information");
        }
        std::fs::create_dir_all(&proc_root).expect("proc");
        std::fs::write(proc_root.join("devices"), devices).expect("devices");
        std::fs::create_dir_all(root.path().join("dev")).expect("dev");
        root
    }

    /// Runs the search over `root` with pretend device numbers by file name.
    fn search(root: &Path, numbers: &[(&str, u32, u32)]) -> Option<NodeGpu> {
        find_under(&root.join("proc"), &root.join("dev"), |path| {
            let name = path.file_name()?.to_str()?;
            numbers
                .iter()
                .find(|(known, _, _)| *known == name)
                .map(|(_, major, minor)| DeviceNumber {
                    major: *major,
                    minor: *minor,
                })
        })
    }

    #[test]
    fn a_node_with_the_driver_loaded_offers_its_three_devices() {
        let root = node(&[("0000:01:00.0", INFORMATION)], PROC_DEVICES);
        let gpu = search(
            root.path(),
            &[
                ("nvidiactl", 195, 255),
                ("nvidia0", 195, 0),
                ("nvidia-uvm", 510, 0),
                ("nvidia-uvm-tools", 510, 1),
                ("nvidia-modeset", 195, 254),
            ],
        )
        .expect("a card");
        assert_eq!(gpu.cards.len(), 1);
        assert_eq!(gpu.cards[0].model, "NVIDIA GeForce RTX 4060");
        let access = gpu.access();
        let dev = root.path().join("dev");
        assert_eq!(
            access.devices,
            vec![
                dev.join("nvidiactl"),
                dev.join("nvidia0"),
                dev.join("nvidia-uvm")
            ]
        );
        assert!(access.listen_socket);
    }

    #[test]
    fn a_device_with_another_number_is_left_out() {
        let root = node(
            &[
                ("0000:01:00.0", INFORMATION),
                ("0000:02:00.0", "Model: second\nDevice Minor: 1\n"),
                ("0000:03:00.0", "Model: twin\nDevice Minor: 1\n"),
            ],
            PROC_DEVICES,
        );
        // The memory device has last boot's major, and the second card's
        // file is some other driver's device.
        let gpu = search(
            root.path(),
            &[
                ("nvidiactl", 195, 255),
                ("nvidia0", 195, 0),
                ("nvidia1", 226, 1),
                ("nvidia-uvm", 509, 0),
            ],
        )
        .expect("a card");
        assert_eq!(gpu.cards.len(), 1);
        assert_eq!(gpu.uvm, None);
        let access = gpu.access();
        assert_eq!(access.devices.len(), 2);
        assert!(!access.listen_socket, "no memory device, no CUDA socket");

        // The tools device in the memory device's place is refused too.
        let gpu = search(
            root.path(),
            &[
                ("nvidiactl", 195, 255),
                ("nvidia0", 195, 0),
                ("nvidia1", 195, 1),
                ("nvidia-uvm", 510, 1),
            ],
        )
        .expect("two cards");
        assert_eq!(gpu.cards.len(), 2, "one file per minor number");
        assert_eq!(gpu.uvm, None);
        assert_eq!(gpu.model_names(), "NVIDIA GeForce RTX 4060, second");
        let unnamed = NodeGpu {
            control: PathBuf::from("/dev/nvidiactl"),
            cards: vec![GpuCard {
                model: String::new(),
                device: PathBuf::from("/dev/nvidia0"),
            }],
            uvm: None,
        };
        assert_eq!(unnamed.model_names(), "NVIDIA");
    }

    #[test]
    fn a_node_without_a_usable_card_offers_nothing() {
        let all = [
            ("nvidiactl", 195, 255),
            ("nvidia0", 195, 0),
            ("nvidia-uvm", 510, 0),
        ];
        // No driver at all.
        let root = node(&[], "Character devices:\n  1 mem\n");
        assert_eq!(search(root.path(), &all), None);
        // The control device is missing or is something else.
        let root = node(&[("0000:01:00.0", INFORMATION)], PROC_DEVICES);
        assert_eq!(search(root.path(), &all[1..]), None);
        assert_eq!(
            search(root.path(), &[("nvidiactl", 195, 254), ("nvidia0", 195, 0)]),
            None
        );
        // The card's own file is missing: the host does not create it.
        assert_eq!(search(root.path(), &[("nvidiactl", 195, 255)]), None);
        // A file too long to be the kernel's is not read.
        let root = node(
            &[(
                "0000:01:00.0",
                &format!("{}\nDevice Minor: 0\n", "x".repeat(70_000)),
            )],
            PROC_DEVICES,
        );
        assert_eq!(search(root.path(), &all), None);
    }

    #[test]
    fn the_real_search_needs_real_devices() {
        // A regular file named like the control device is not a device.
        #[cfg(target_os = "linux")]
        {
            let root = node(&[("0000:01:00.0", INFORMATION)], PROC_DEVICES);
            let dev = root.path().join("dev");
            std::fs::write(dev.join("nvidiactl"), b"").expect("file");
            assert_eq!(
                find_under(&root.path().join("proc"), &dev, character_device_number),
                None
            );
            assert_eq!(
                character_device_number(Path::new("/dev/null")),
                Some(DeviceNumber { major: 1, minor: 3 })
            );
            assert_eq!(character_device_number(&dev), None);
        }
        // Whatever this machine has, the search does not fail.
        let _ = find();
    }

    #[test]
    fn a_card_is_granted_only_with_the_switch_on_and_the_plugin_allowed() {
        let card = || {
            Some(NodeGpu {
                control: PathBuf::from("/dev/nvidiactl"),
                cards: vec![GpuCard {
                    model: "card".to_string(),
                    device: PathBuf::from("/dev/nvidia0"),
                }],
                uvm: None,
            })
        };
        let unsearched = || -> Option<NodeGpu> { panic!("no search without a grant") };
        assert_eq!(decide(false, true, unsearched), None);
        assert_eq!(decide(true, false, unsearched), None);
        assert_eq!(decide(true, true, || None), None);
        let access = decide(true, true, card).expect("a grant");
        assert_eq!(access.devices.len(), 2);
        assert!(!access.listen_socket);

        // The node's switch, as enrollment and the heartbeat set it. Other
        // tests of this process enroll nodes with the default, on.
        set_node_allows(true);
        assert!(node_allows());
        let files = tempfile::tempdir().expect("tempdir");
        let manifest = bookclerk_plugin_manifest::parse(
            "api_version = 3\nid = \"plain\"\nruntime = \"native\"\ncommand = \"./plain\"\n\
             entrypoints = [\"storage\"]\n[capabilities.network]\nmode = \"deny\"\n",
        )
        .expect("manifest");
        let plugin = DiscoveredPlugin::for_test(
            manifest,
            files.path().to_path_buf(),
            files.path().join("plain"),
        );
        assert_eq!(access_for(&plugin, None), None, "it does not ask");
    }

    #[test]
    fn only_a_driver_file_that_exists_is_named_to_the_guest() {
        let folder = tempfile::tempdir().expect("tempdir");
        let missing = folder.path().join("missing.json");
        let present = folder.path().join("nvidia_icd.json");
        std::fs::write(&present, "{}").expect("write");
        let named = |files: &[&Path]| {
            guest_env_with(Path::new("/state/data"), first_file(files).as_deref())
                .into_iter()
                .find(|(name, _)| *name == "VK_DRIVER_FILES")
                .map(|(_, value)| value)
        };
        assert_eq!(named(&[&missing]), None);
        assert_eq!(
            named(&[&missing, &present]),
            Some(present.clone().into_os_string())
        );
        // The same file is the one the jail is told it may read.
        assert_eq!(first_file(&[&missing, &present]), Some(present));
    }

    #[test]
    fn only_a_jail_with_a_card_may_read_the_driver_file() {
        let file = PathBuf::from("/etc/vulkan/icd.d/nvidia_icd.json");
        let access = GpuAccess {
            devices: vec![PathBuf::from("/dev/nvidiactl")],
            listen_socket: true,
        };
        assert_eq!(
            jail_reads_with(Some(&access), || Some(file.clone())),
            std::slice::from_ref(&file)
        );
        assert!(jail_reads_with(Some(&access), || None).is_empty());
        assert!(jail_reads_with(None, || Some(file)).is_empty());
        // This node's own answer is the file the loader is pointed at.
        assert_eq!(
            jail_reads(Some(&access)),
            Vec::from_iter(vulkan_driver_file())
        );
    }

    #[test]
    fn a_guest_with_a_card_keeps_its_caches_in_its_own_folder() {
        let env = guest_env(Path::new("/state/data"));
        let get = |key: &str| {
            env.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            get("XDG_CACHE_HOME"),
            Some(OsString::from("/state/data/.cache"))
        );
        assert_eq!(
            get("CUDA_CACHE_PATH"),
            Some(OsString::from("/state/data/.cache/cuda"))
        );
        assert_eq!(
            get("VK_LOADER_LAYERS_DISABLE"),
            Some(OsString::from("~implicit~"))
        );
        if let Some(driver_file) = get("VK_DRIVER_FILES") {
            assert!(Path::new(&driver_file).is_file());
        }
    }
}
