# Holder protocol versions are not negotiated

2026-12-24

Holders outlive upgrades, and the design had each side speak the lower of the
two versions. `read_holder_msg` refuses every frame version but
`HOLDER_PROTOCOL_VERSION` (`UnsupportedVersion`); the header check comes before
the holder's `negotiated_version` can differ. So raising the version would
strand running holders. Until it is built, a change is a new message behind a
capability. When it is, test a new server against holders of each released
version, and a new holder against each released server.
