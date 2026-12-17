# Contributing to Requiem

Start with [development](docs/development.md) to run the current project. For the planned
clients, see the [roadmap](ROADMAP.md) and [target layout](docs/multiplatform/repository-layout.md).

## Pick a change

1. Check [#59](https://github.com/davalonie/requiem/issues/59) and the relevant platform issue. Read the phase you intend to tackle.
   Desktop and iOS both have experiments that can run before the shared player exists.
2. Describe the scope on the issue. If it changes a shared command, event or playback rule,
   agree on an example in [#61](https://github.com/davalonie/requiem/issues/61) before different clients implement it.
3. Branch from up-to-date `main`. Keep directory moves, behavior changes and switches
   between old and new implementations in separate pull requests where practical.

## Submit a pull request

- Link the issue, identify the platforms affected and describe what a listener can verify.
  Use a closing keyword only when the entire issue is done.
- List the tests run and any untested devices. Separate a build result from a playback result.
  For shared rules include a reproducible scenario with an initial state, actions and expected outcome.
- Use the fictitious [lab](docs/development.md) for examples. Keep credentials, signing files,
  real libraries and local build outputs out of commits, screenshots and logs.
- Keep the required `validate` check passing. If paths change, update the path filters and
  build consumers in the same PR. Check links and diagrams for documentation changes.

Issue titles and discussion can be in Spanish. Keep repository guides in English.
Use the parent issue and milestones for progress. The [roadmap label](https://github.com/davalonie/requiem/labels/roadmap)
is an optional filter. Contributors can work without maintaining a separate set of status labels.
