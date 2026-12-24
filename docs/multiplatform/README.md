# Requiem 1.0 technical plan

**Target architecture.** For what runs today, see [current architecture](../architecture.md)
and [development](../development.md). For assignments, milestones and live status, use
[the roadmap](../../ROADMAP.md) and [#59](https://github.com/davalonie/requiem/issues/59).

| Question | Guide |
| --- | --- |
| Which layer makes a playback decision? | [Architecture](architecture.md) |
| Where should a change go? | [Repository layout](repository-layout.md) |
| What rules should be identical on every client? | [Rust Core](core.md) |
| What do UI, service and player exchange? | [Platform contract](platform-contract.md) |
| Which external services may the server ask, and what may it send? | [Providers](providers.md) |
| How are radios, lists and the end of a queue chosen, and why each song? | [Recommendations](recommendations.md) |
| When is a song of an import the one asked for? | [Recognising a song](matching.md) |
| How do I run the Rust server and check its limits? | [Server lifecycle](server.md) |
| How do I create users, sign in and link Authentik? | [Accounts and sessions](accounts.md) |
| How are accounts, listens, playlists and caches stored? | [Storage](storage.md) |
| How does an installation move from 0.X to 1.0, and back? | [Conversion](conversion.md) |
| How is the installed app built, and what may its interface do? | [Installed app](app.md) |
| How can a platform start before the Core exists? | [Desktop](desktop.md) · [iOS](ios.md) · [Android](android.md) · [Browser](web.md) |
| What did 0.X cost, what does 1.0 cost, and what may a change not exceed? | [Comparison](performance.md) |
| Which outputs need testing or signing? | [Build and release](build-and-release.md) |
| How do we keep current installations working? | [Migration](migration.md) |

Keep stable design decisions here. Record changing progress, evidence and blockers in the
corresponding issues so contributors have one place to update them.
