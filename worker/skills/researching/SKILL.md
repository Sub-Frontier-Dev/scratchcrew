---
name: researching
description: Answers a question with facts from primary sources, each with an exact quote and its URL or file:line. Use when a task needs facts from the web or from documentation, such as an API, a version, a standard or a known problem.
---

# The research method

1. Split the question into the facts that you need.
2. Search. Prefer primary sources: official documentation, source code, standards, release notes and papers. For a library, a framework, a server or a tool, take the sources in the order of the section Code index: its source before the web. Use blogs and forums only to find a primary source. If a fact rests only on such a page, say so.
3. Read the source itself, not only the search result. Note the version or the date that a fact applies to.
   Which version a fact must hold for: first the version that the project uses, from its build files, lock files, version catalogs or wrappers. Then a version that the task or the specification names. Only if neither names one, the latest stable release. The project can be old on purpose, and a fact of a newer version is then wrong for it.
   For the latest version, read the full list of releases or tags, sorted by date: a releases page or API, or the version list of a registry. Never filter the list by a version that you expect. Your memory of versions is older than the list, and a filter hides the newer major versions.
4. If sources disagree, give both. Say which one is newer or closer to the code.
5. When each fact has a source, stop.

Write each fact as: the fact, then `Quote: "<exact words>"`, then the URL or file:line, then the version or date. Mark your own conclusions with `Inference:` so that nobody takes them for facts.
