# Object operations in the web console

Open the **Objects** page, enter a complete object key (for example,
`demo/example.txt`), and choose a local file for PUT, GET to download its
current data, or DELETE to create a delete marker. The object browser also
populates the key input when an object is selected. PUT and DELETE require
confirmation. The browser is limited to 16 MiB per object; use the native
object API for larger objects. Writes must reach the current metadata leader;
the console reports the leader if the connected node is a follower.

The web session is authenticated through the configured web-console Basic
authentication accounts. Viewers may download only objects that their
identity can read. Administrators may write objects only where native access
policies and object ACLs allow. The console never accepts browser-provided
UID, GID, privilege, or retention-bypass headers. By default each account has
its own namespaced principal. An administrator configuring the cluster may
explicitly associate a web account with an existing trusted Unix principal,
for example in the demo configuration:

```json
{
  "web_console": {
    "object_unix_identities": {
      "admin": {"uid": 1000, "gids": [1000]}
    }
  }
}
```

This association grants that web identity the native permissions of the
configured Unix principal. Configure it only for accounts that should have
those permissions. The demo maps its administrator to the same UID/GID used
by its example native requests. This is not a global ACL bypass.

## Retention and lifecycle

In **Buckets**, choose governance or compliance retention and enter a positive
whole number of minutes, hours, days, months, or years. Minutes and hours are
fixed durations; days are 24-hour periods. Months and years are calendar
durations in UTC, clamped to the final day of shorter months. Saving converts
the duration to an absolute UTC deadline, in accordance with the existing
bucket retention metadata format. It is not a rolling per-upload duration.
Editing unrelated fields preserves an existing deadline; explicitly entering
a new period calculates a new one from the time of the edit.

Bucket defaults apply to subsequent writes, not retroactively to existing
versions. DELETE creates a logical delete marker, not a physical purge. A
compliance-retained or legally held version remains protected by the native
object/version deletion rules. The console does not expose privileged bypass
or version purge operations.

The demo smoke workflow verifies object upload, download, logical deletion,
native/console identity interoperability, unauthenticated access denial and
compliance version protection. Recreate older demo environments to use the
updated console configuration and image.
