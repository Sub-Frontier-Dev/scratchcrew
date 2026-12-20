Status: done

# Plan: Viewing History Service

## Specification

- `SPEC.md`: the requirements.

## Conventions

Services: the Jellyfin `/Sessions` call, as the research notes give it.

**Stack (binding):** Quarkus **3.40.2** (never 4), Kotlin **2.5.0** if the Quarkus Gradle integration accepts it, else **2.4.10** (the SQLite/Kotlin spike decides and records the value; everything here works on both), Java **25** (toolchain + `jvmTarget`), Gradle **9.9.3** via committed wrapper, Hibernate ORM + Panache Kotlin, Flyway and Testcontainers as managed by the `io.quarkus.platform:quarkus-bom:3.40.2` enforced platform, quarkus-jdbc-sqlite **3.0.11**, quarkus-wiremock-test **1.8.1**. 100% Kotlin. Project name / root package: **`viewing-history` / `com.viewinghistory`**.

## Design

Precedent: none, a new product
Shape: one base, the parts beside it and a join.
New: none

## Chosen values

| Value | Used by | Basis |
|---|---|---|
| `completed = percentComplete >= 90.0` | Task 7 | SPEC names no threshold; consumers filter ≥60 s watch time |

## Facts to prove

none

## Task 1: Base — build, wrapper, config, schema types, ports, resource stubs

Role: senior — writes everything later tasks share, so its files must be complete.
Minutes: 45
Base: yes

Goal: `./gradlew build` compiles a Quarkus 3.40.2 + Kotlin project with entities, repositories, DTOs, ports, REST-client interface, annotated endpoint stubs, YAML config and the Kotlin linter wired; `./gradlew ktlintCheck` passes.

Read first: the Panache Kotlin API in code index project `lib-maven-io.quarkus.quarkus-hibernate-orm-panache-kotlin-3.40.2` (`PanacheRepository`, `PanacheEntity`); the Quarkus Kotlin REST-client codestart (quoted in Conventions); the Data model section above.

Use: enforced platform `io.quarkus.platform:quarkus-bom:3.40.2`; `io.quarkus:quarkus-kotlin`, `quarkus-hibernate-orm-panache-kotlin`, `quarkus-flyway`, `quarkus-jdbc-postgresql`, `quarkus-jdbc-sqlite`, `quarkus-config-yaml`, `quarkus-rest-jackson`, `quarkus-rest-client-jackson`, `quarkus-scheduler`, `quarkus-smallrye-openapi`, `quarkus-container-image-jib`, `quarkus-arc` (all BOM-managed); test: `io.quarkus:quarkus-junit5`, `io.rest-assured:rest-assured` (BOM-managed), `io.quarkiverse.wiremock:quarkus-wiremock-test:1.8.1` and `io.quarkiverse.wiremock:quarkus-wiremock:1.8.1`; plugins `io.quarkus` 3.40.2, `org.jlleitschuh.gradle.ktlint` 15.0.0.

Constraints: change **only** the files listed under Change; no test sources; no migration SQL (Task 12 owns it); no dev-runtime files; the Kotlin version is the one the SQLite/Kotlin spike records (default 2.5.0, fallback 2.4.10); the wrapper must be 9.9.3.

Change (all `create` unless noted):

1. `settings.gradle.kts` — `rootProject.name = "viewing-history"`.
2. `gradle.properties` — `kotlin.code.style=official`, `org.gradle.jvmargs=-Xmx2g`, `org.gradle.parallel=true`.
3. `build.gradle.kts` — plugins `kotlin("jvm") version "<SPIKE_KOTLIN_VERSION>"` and `kotlin("plugin.allopen")` with the same version, `id("io.quarkus") version "3.40.2"`, `id("org.jlleitschuh.gradle.ktlint") version "15.0.0"`; `java { toolchain { languageVersion = JavaLanguageVersion.of(25) } }`; `kotlin { compilerOptions { jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_25; freeCompilerArgs.add("-Xjsr305=strict") } }`; dependencies per Use; `ktlint { version.set("2.0.0") }`.

Steps:
1. Read the Panache Kotlin API and the codestart.
2. Create the build files and run `gradle wrapper --gradle-version 9.9.3`.
3. Create the Kotlin files in the order above.
4. Create `application.yml`, `.editorconfig`, `.gitignore`.

Acceptance criteria:
1. `./gradlew build` exits 0 — 100% Kotlin, Quarkus 3.40.2, Panache repositories, dev/test provisioning dependencies on the classpath (C1, C3, C5, C11, C12).
2. `./gradlew ktlintCheck` exits 0.
3. `grep -q "gradle-9.9.3" gradle/wrapper/gradle-wrapper.properties` (C2) and `grep -q "JVM_25" build.gradle.kts` (C4).

Check: `./gradlew build ktlintCheck && ls gradlew && grep -q "gradle-9.9.3" gradle/wrapper/gradle-wrapper.properties`

Depends on: none

## Task 4: Jellyfin DTO mapping tests

Role: coder — one test file against base DTOs.
Minutes: 15

Goal: prove the base DTOs deserialize the actual Jellyfin `/Sessions` JSON in both PascalCase and camelCase.

Read first: the DTO file and the REST-client interface created by Task 1; the `SessionInfoDto` field list in the Data model/Chosen values sections.

Use: Jackson `ObjectMapper` (BOM-managed `com.fasterxml.jackson.core:jackson-databind`), the `@JsonProperty`/`@JsonAlias`/`@JsonIgnoreProperties` annotations already on the DTOs; JUnit 5 from `io.quarkus:quarkus-junit5`.

Change: create `src/test/kotlin/com/viewinghistory/jellyfin/JellyfinDtosTest.kt`.

Steps:
1. Read the DTO file to confirm every field name and alias.
2. Embed one `/Sessions` fixture in PascalCase (`Id`, `UserId`, `UserName`, `DeviceId`, `PlayState` with `PositionTicks: 60000000`, `NowPlayingItem` with `Type: "Episode"`, `SeriesId`, `ParentIndexNumber: 2`, `IndexNumber: 5`, `RunTimeTicks: 150000000`, `ProviderIds: {"Imdb": "tt1111111", "Tmdb": "7"}`).
3. Parse it into `List<JellyfinSession>` with a plain `ObjectMapper()` and assert every field.
4. Parse the same JSON rewritten in camelCase (`userId`, `playState`, `positionTicks`, `nowPlayingItem`, `providerIds`) and assert identical values (the aliases carry this).
5. Add two unknown fields to the fixture and assert parsing still succeeds.

Example: `RunTimeTicks: 150000000` maps to `item.runTimeTicks == 150000000L` (ticks are 100 ns each).

Acceptance criteria:
1. PascalCase fixture parses with all fields mapped (C14).
2. camelCase variant parses to identical values; unknown fields ignored.
3. `./gradlew test --tests "com.viewinghistory.jellyfin.JellyfinDtosTest"` passes with at least 3 tests.

Check: `./gradlew test --tests "com.viewinghistory.jellyfin.JellyfinDtosTest" ktlintCheck`

Do not: change the DTO file (fix the fixture if a field mismatches — the fixture follows the OpenAPI spec); add a mocking library.

Depends on: 1

## Task 5: Movie external-ID extractor

Role: coder — pure logic against a fake client.
Minutes: 20

Goal: the movie extractor returns a `ResolvedPlayback` for sessions playing a Movie and `null` for anything unusable.

Read first: the `PlaybackResolver` port, the `JellyfinClient` interface and the fixture style that the ticket of Task 4 gives.

Use: the base interfaces `PlaybackResolver`/`JellyfinClient`/`JellyfinSession` (package `com.viewinghistory.jellyfin`); a hand-written Kotlin fake implementing `JellyfinClient` (no mocking library); JUnit 5.

Change: create `src/main/kotlin/com/viewinghistory/jellyfin/MovieIdExtractor.kt` and `src/test/kotlin/com/viewinghistory/jellyfin/MovieIdExtractorTest.kt`.

Steps:
1. Write the extractor as `@ApplicationScoped class MovieIdExtractor @Inject constructor(private val client: JellyfinClient) : PlaybackResolver`.
2. Logic: return `null` when there is no now-playing item, when its `Type` is not `Movie`, when its `MediaType` is not `Video`, or when neither `Imdb` nor `Tmdb` is present in `ProviderIds` (key match case-insensitive).
3. Otherwise call `client.getItems(ids = item.id, fields = "ProviderIds", userId = session.userId)` and read provider IDs from `items.first()` (fall back to the item's own map when the call returns an empty list).
4. Convert ticks: position = `playState.positionTicks / 10_000`, duration = `item.runTimeTicks / 10_000` (0 when null); build the `ResolvedPlayback` with `type = MOVIE`, the two IDs, and everything else null.
5. Test the five cases with the fake client, which records every call: movie with Imdb+Tmdb resolves with correct ms values; live-TV (`Type` not Movie) and music (`MediaType` Audio) return null; a movie without any provider ID returns null and no `getItems` call happened; keys match case-insensitively on the item and from the `/Items` response.

Example: session with item type Movie, `ProviderIds {"IMDB": "tt1111111", "tmdb": "7"}` → `ResolvedPlayback(MOVIE, imdbId="tt1111111", tmdbId="7", tvdbId=null, seasonNumber=null, episodeNumber=null, positionMs=6000, durationMs=15000)` for the Task 4 tick values.

Acceptance criteria:
1. Movie with Imdb+Tmdb resolves with correct ms values (C15).
2. Live-TV and music sessions return null without crashing (C21).
3. A movie without any provider ID returns null and triggers no client call (C22).
4. Provider-ID keys match case-insensitively (C62).

Check: `./gradlew test --tests "com.viewinghistory.jellyfin.MovieIdExtractorTest" ktlintCheck`

Do not: touch the episode extractor, the tracker, or the poller; parse dates; persist anything.

Depends on: 1

## Task 6: Episode/series external-ID extractor

Role: coder — sibling of Task 5.
Minutes: 20

Goal: the episode extractor returns the parent series' external IDs plus season and episode numbers; `null` for unusable items.

Read first: the `PlaybackResolver` port, the `JellyfinClient` interface, and the movie extractor (the shape to mirror).

Use: base interfaces from `com.viewinghistory.jellyfin`; hand-written fake client; JUnit 5.

Change: create `src/main/kotlin/com/viewinghistory/jellyfin/EpisodeIdExtractor.kt` and `src/test/kotlin/com/viewinghistory/jellyfin/EpisodeIdExtractorTest.kt`.

Steps:
1. Write `@ApplicationScoped class EpisodeIdExtractor @Inject constructor(private val client: JellyfinClient) : PlaybackResolver`.
2. Return `null` when there is no now-playing item, its `Type` is not `Episode`, or `SeriesId` is null.
3. Fetch the episode item (`getItems` with fields ProviderIds): season number = `ParentIndexNumber`, episode number = `IndexNumber`; if either is null return `null` (an episode without them is not queryable).
4. Fetch the series item by `SeriesId` the same way and take the series' provider IDs (never the episode's own).
5. Build `ResolvedPlayback(type = EPISODE, imdbId/tmdbId/tvdbId from the series, seasonNumber, episodeNumber, ...)` with the same tick→ms conversion; test the five cases with the fake.

Example: episode with series provider IDs Imdb tt9 / Tmdb 10 / Tvdb 99, `ParentIndexNumber 2`, `IndexNumber 5` → `ResolvedPlayback(EPISODE, imdbId="tt9", tmdbId="10", tvdbId="99", seasonNumber=2, episodeNumber=5, ...)`.

Acceptance criteria:
1. Episode with a fully-IDed series resolves to the series' three IDs plus season/episode numbers (C16).
2. Missing `SeriesId`, missing `IndexNumber`, or a series without any provider ID each return null (C21, C22).

Check: `./gradlew test --tests "com.viewinghistory.jellyfin.EpisodeIdExtractorTest" ktlintCheck`

Do not: touch the movie extractor; look up the episode's own provider IDs as the result.

Depends on: 1

## Task 7: Session tracker (dedup, progress, completion)

Role: coder — pure state logic against a fake sink.
Minutes: 20

Goal: successive polls of one session update one record; completed records are never reopened; each re-watch becomes a new record.

Read first: the `PlaybackSink` port and `ResolvedPlayback` from Task 1; the session-adoption rule in the Data model; the 90 % threshold in Chosen values.

Use: base interfaces `PlaybackSink`, `OpenRecord`, `PlayRecordUpdate`; a hand-written in-memory fake sink; JUnit 5.

Change: create `src/main/kotlin/com/viewinghistory/jellyfin/SessionTracker.kt` and `src/test/kotlin/com/viewinghistory/jellyfin/SessionTrackerTest.kt`.

Steps:
1. Write `@Singleton class SessionTracker @Inject constructor(private val sink: PlaybackSink)` with `fun onPlayback(resolved: ResolvedPlayback, mediaItemId: Long)`.
2. Compute `percentComplete = if (durationMs > 0) positionMs * 100.0 / durationMs else 0.0` and `completed = percentComplete >= 90.0`.
3. `val open = sink.findOpen(resolved.userId, resolved.deviceId, mediaItemId)`; if non-null call `sink.updateProgress(open.id, update)`, else `sink.insert(update)` — the tracker stays stateless, session identity lives in the open record.
4. Test with the fake sink (in-memory map recording calls): two polls of one session → one insert then one updateProgress on that id; a poll after completion (findOpen returns null) → a new insert; 90000/100000 ms → percent 90.0 completed true; 89999/100000 → completed false; duration 0 → percent 0.0 completed false.

Example: first poll (no open record) → one insert; second poll same user/device/item → one updateProgress on that record's id.

Acceptance criteria:
1. Two polls of one session produce exactly one insert then one updateProgress (C18).
2. A poll after completion inserts a new record (C19).
3. Threshold behavior: 90 % completes, below does not, unknown duration never completes (C20).
4. The tracker holds no mutable session state of its own — records are keyed on external IDs via the media item (C17), and the state transitions (open → updated → completed → new session) are covered by these unit tests (C63).

Check: `./gradlew test --tests "com.viewinghistory.jellyfin.SessionTrackerTest" ktlintCheck`

Do not: add in-memory session maps; change the `PlaybackSink` port.

Depends on: 1

## Task 8: Acceptance tests from the specification

Role: senior — derives the scenarios from the specification alone, apart from the unit tests.
Acceptance tests: yes

Goal: acceptance tests of the public API against a fake Jellyfin, one for each requirement that a user can see.

Read first: `SPEC.md` and the `## Conventions` section; no source of the implementation.

Constraints: create only `src/acceptanceTest/`; the tests have their own Gradle task `acceptanceTest`.

Acceptance criteria:
1. `./gradlew compileAcceptanceTestKotlin` exits 0.

Check: `./gradlew compileAcceptanceTestKotlin`

Depends on: 1

## Task 9: End

Role: senior — runs the acceptance tests against the joined parts.
User documentation: yes

Goal: the acceptance tests pass against the built service.

Read first: the reports of Tasks 4 to 8.

Constraints: change no test of Task 8.

Acceptance criteria:
1. `./gradlew acceptanceTest` exits 0.

Check: `./gradlew acceptanceTest`

Depends on: 4, 5, 6, 7, 8

## Open questions

1. **Kotlin 2.5.0 vs 2.4.10** — decided empirically by the SQLite/Kotlin spike (decisions D4 prescribes the method). Recommendation: 2.5.0; the base ticket inlines the fallback.

4. **Jellyfin dev image tag** — `latest` is chosen because the spec pins no version; pin the tag recorded by the Jellyfin spike if reproducibility is wanted.

## Risks

- **quarkus-jdbc-sqlite 3.0.11 × Quarkus 3.40.2 is unproven upstream** (research "Not found"); Task 2 is the gate. If it fails on the JVM, Tasks 20, 23 and 24 must be replanned.
- **Native image build time/memory on this machine** (6 GB worker limit; the native compile runs in a Podman container outside the worker limit, but Podman's VM memory is unknown). Task 24 is timeboxed and records a fallback. Affects Task 24 only.
