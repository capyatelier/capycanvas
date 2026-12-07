# GTK parity reference

Start with the [Linux guide](../../docs/development/linux.md#gtk-parity-reference).
This client is kept only so the [parity audits](../../docs/ui/toolkit.md#parity-audits)
can read it, and is deleted once they pass. Don't add features or UI here; build
them in the ctk crates ([toolkit](../../docs/ui/toolkit.md)), which
`apps/layer-linux-gpu` runs.

- Native tests need a Wayland session and a hardware GPU. Run them one per process
  through `tools/performance/workspace-motion.sh gtk --native-test=<name>`, which
  starts a private display with isolated settings; never inject input into the
  desktop session.
