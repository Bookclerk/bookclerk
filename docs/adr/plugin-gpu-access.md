# ADR: Giving a jailed plugin a GPU

- **Status:** Accepted
- **Date:** 2026-12-29
- **Related:** [`transcripts.md`](transcripts.md),
  [`linux-jail-kernels.md`](linux-jail-kernels.md),
  [`plugin-workers-rpc-workerd.md`](plugin-workers-rpc-workerd.md)

## Context

The [transcripts record](transcripts.md) makes the CPU the baseline for
speech models and says a node with a GPU should prefer it. A ten-hour book
takes Whisper about an hour on four cores and about a quarter of that on a
mid-range graphics card. It left open how a jailed guest is given a GPU,
because that widens what the guest can reach.

A native guest today reaches no device but `/dev/null`, `/dev/zero`,
`/dev/full` and the two random sources, may create no socket, and may start
no process. A GPU driver is a large kernel interface reached through device
files, and nothing in the jail limits how much of the card a guest uses.

What a GPU needs was measured on Linux 7.3 with an NVIDIA RTX 4060 and
NVIDIA's own driver, inside a test jail that used the same Landlock and
seccomp rules as the Linux jail:

| | Vulkan | CUDA |
| --- | --- | --- |
| Device files, each with read, write and ioctl | `/dev/nvidiactl`, `/dev/nvidia0` | the same and `/dev/nvidia-uvm` |
| Sockets | none | one Unix `SOCK_SEQPACKET` socket the driver creates, binds and listens on |
| New read paths | none (`/usr` is already readable) | none |
| New processes | none | none |
| Other files | none | `libdevice.10.bc` from NVIDIA's CUDA toolkit |
| Small test, first run / later runs | 2.0 s / 0.6 s | 1.1 s / 0.7 s |
| Whisper, whole books | 32 times real time | 39 times real time |

Everything else the driver tries can stay refused, and it still works:
`/dev/nvidia-modeset`, `/dev/nvidia-uvm-tools`, all of `/dev/dri`,
`/sys/bus/pci`, `/proc/driver/nvidia`, every connection to a display server
or to D-Bus, and, for the CUDA socket, connecting, accepting, sending and
receiving. The jail added no measurable time.

Three findings shape the decision:

- **A refused card is not an error to the runtime.** When the device files
  are refused, Vulkan quietly offers a software renderer, which ran the
  test fifteen times slower than the card and several times slower than the
  CPU path. The runtime's default device for CUDA panics instead.
- **The driver tries to create missing device files** by running a setuid
  helper, which a jailed guest cannot start.
- **From Landlock ABI 5 (Linux 6.10), ioctl on a device is its own right.**
  Without it the files open and the card is still not found.

Cards with other drivers (AMD and Intel through Mesa), several cards in one
node, older NVIDIA drivers, macOS and Windows were not measured.

## Decision

1. **A GPU is a declared capability.** A native plugin asks for it with
   `[capabilities.gpu]` in `plugin.toml`. A plugin that does not ask never
   gets a device file, and `runtime = "workerd"` plugins cannot ask. The
   capability is optional by nature: a plugin that declares it must still
   work without it.
2. **Who gets it.** A host-controlled first-party model plugin gets the GPU
   without a question when the node has one, as the owner decided for the
   transcripts design. Any other plugin gets it only after an operator
   approves it, the same way a network grant is approved before a plugin is
   enabled. Every node has a switch that turns GPU use off for all plugins
   on it (`bookclerk nodes set`), for an operator who does not want the
   driver exposed to a jail at all.
3. **The host names the devices, not the guest.** Before a spawn, the host
   looks for the card's device files itself and puts only those it finds
   into the jail policy, with read, write and device ioctl. It never
   creates them and never lets a guest's manifest name a path. When none
   are found, the guest is spawned exactly as today.
4. **The grant is the measured minimum.** On Linux with NVIDIA's driver it
   is `/dev/nvidiactl`, one `/dev/nvidia<N>` per card, and
   `/dev/nvidia-uvm`; and, because CUDA needs it, the right to create one
   kind of socket, a Unix `SOCK_SEQPACKET` one, and to bind and listen on
   it. A jail that takes the socket loses `connect`, `accept` and `accept4`
   for every socket, so it can neither reach nor answer anyone, and only a
   guest with no network is offered it. Nothing under `/dev/dri`, `/sys` or
   `/proc` is added, and the guest still starts no process.
5. **CUDA first, then Vulkan, then the CPU.** The plugin tries each in that
   order in one process: it lists the devices, runs a small trial on the
   one it found, and takes the next when the trial fails. It accepts only a
   hardware adapter, so the software renderer is never used, and the host
   points the Vulkan loader at the card's own driver file and turns
   implicit layers off (`VK_DRIVER_FILES`, `VK_LOADER_LAYERS_DISABLE`).
   The CPU path is the 8-bit model on the Rust runtime, unchanged, and it
   is not an in-process fallback of any kind: all three run inside the same
   jailed guest.
6. **Caches stay in the guest's own state.** Compiled shaders and CUDA
   kernels go under the guest's data folder (`XDG_CACHE_HOME`,
   `CUDA_CACHE_PATH`), which it can already write. No new writable path.
7. **Nodes report what they have.** The plugin reports the device it ended
   up on with its health, and the node's heartbeat carries whether a GPU is
   present and granted, so the scheduler can prefer such a node for
   transcription and an operator can see why a node is slow.
8. **Linux with NVIDIA's driver first.** Mesa drivers on Linux, Metal on
   macOS and Windows each need their own measurement and their own
   amendment to this record before a grant exists for them. Until then
   those nodes use the CPU.

## Consequences

- A plugin with the grant can call into the GPU driver, which is far more
  kernel code than a jailed guest reaches today. A flaw in that driver is a
  way out of the jail that did not exist before. First-party model plugins
  read audio and model files only, and they have no network, which limits
  what a way in would look like; the node switch is there for an operator
  who still does not accept it.
- Nothing limits a guest's use of the card. A plugin with the grant can
  fill the card's memory or keep it busy, and other programs on the node
  feel that. The memory limit of the jail covers main memory only.
- Whether a card clears its memory between programs is the driver's
  business. A plugin with the grant should be assumed able to see what
  other programs left on the card.
- A no-network native guest on a node with an NVIDIA card can create one
  kind of Unix socket again, which
  [the kernels record](linux-jail-kernels.md) had closed. It cannot connect
  or accept, so the socket reaches nothing, but the seccomp filter has one
  more shape to keep right and to test. Another program of the same user
  can connect to the listening socket; it is never answered, but NVIDIA's
  driver then keeps one core busy until the guest ends.
- CUDA needs `libdevice.10.bc`, which belongs to NVIDIA's CUDA toolkit and
  not to the driver. NVIDIA's licence names it among the files an
  application may carry, so the GPU build of a plugin carries it,
  unmodified, in its own folder where only the plugin reads it, with
  NVIDIA's terms beside it in the package's notices. Those terms ask that
  the application's own terms be consistent with them, which is the owner's
  reading for this project and stays on the list for legal review. Packages
  still suggest NVIDIA's toolkit, and they never require it: a node whose
  CUDA trial fails uses Vulkan.
- A plugin built with both GPU runtimes is about 140 MB against about 10 MB
  today, so GPU support is a build of its own for the platforms that have
  a grant, not part of every package.
- Before Linux 6.10 Landlock cannot refuse ioctl on a device file a guest
  may open, so on those kernels the grant is the same and only the
  explanation in `bookclerk plugins doctor` differs.
- The grant, its seccomp shape and the host's device lookup are part of the
  security surface and ship with tests that demand enforcement, as the
  rest of the jail does.
