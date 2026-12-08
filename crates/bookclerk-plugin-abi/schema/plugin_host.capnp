# Bookclerk host-private plugin ABI extensions (`api_version = 2`).
#
# Not part of the public plugin author contract. Host ↔ first-party database
# adapter guests only. Interactive transactions are public
# `AdapterDatabaseSession` handle methods (`beginTransaction`), not a
# host-private interface.
@0xb7c4e2f91a0835d2;

using Plugin = import "plugin.capnp";

interface HostAdapterDatabaseSession {
  # Retired: the host-private interactive `begin`. Kept so `execute` keeps
  # its wire ordinal for installed guests built before the handle methods;
  # current guests answer it unimplemented.
  retiredBegin @0 () -> ();
  # Host-private envelope execute (guest receipt persist on the adapter).
  execute @1 (request :Plugin.AdapterExecuteRequest) -> (result :Plugin.ExecuteResultReply);
}
