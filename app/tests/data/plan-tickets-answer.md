Status: done

The corrected tickets of tasks 5 and 6:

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
