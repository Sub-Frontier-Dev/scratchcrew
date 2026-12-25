//! The search index of one documentation in all its versions: a folder with a tantivy index. Most
//! sections stay the same from one version to the next, so a section is kept once, under a checksum of
//! its content, and a version is the list of its sections. A page is too large for that: some projects
//! keep a whole book in one file. A search can cover several documentations at once.
//! Then all count together for how rare a word is, so that their scores compare.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tantivy::collector::{DocSetCollector, FilterCollector, TopDocs};
use tantivy::query::{Bm25StatisticsProvider, BooleanQuery, BoostQuery, DisjunctionMaxQuery, EnableScoring, Occur, Query, TermQuery};
use tantivy::schema::{FAST, Field, INDEXED, IndexRecordOption, STORED, Schema, TantivyDocument, TextFieldIndexing, TextOptions, Value};
use tantivy::tokenizer::{Language, LowerCaser, SimpleTokenizer, Stemmer, TextAnalyzer, TokenStream};
use tantivy::{DocAddress, Index, IndexWriter, Searcher, Term};

use super::sections::Section;

const WORDS: &str = "docs";
/// The memory of the writer. An index of a large documentation needs no more.
const WRITER_BYTES: usize = 50_000_000;
/// Words of a question that say nothing about its subject.
const EMPTY_WORDS: [&str; 40] = [
    "a", "an", "the", "how", "to", "do", "does", "i", "is", "are", "in", "of", "for", "with", "and", "or", "my", "on", "it", "its", "be", "can", "what", "which", "when", "where",
    "from", "that", "this", "so", "use", "using", "by", "at", "as", "if", "we", "should", "there", "you",
];

/// A page of a documentation.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    /// Its path below the address of the documentation, without a version.
    pub path: String,
    pub sections: Vec<Section>,
}

/// The checksum of a section: the same text under the same headings of the same page has the same one.
pub(crate) type SectionId = u64;
/// An agent copies the id of a section from an answer, so it stays short. With so many bits, two
/// sections of one documentation do not meet.
const ID_BITS: u32 = 48;

fn id(path: &str, section: &Section) -> SectionId {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    for text in std::iter::once(path).chain(section.trail.iter().map(String::as_str)).chain([section.text.as_str()]) {
        // The length parts two texts that follow each other.
        digest.update(&(text.len() as u64).to_le_bytes());
        digest.update(text.as_bytes());
    }
    let first = digest.finish().as_ref().iter().take(8).fold(0, |id, byte| id << 8 | u64::from(*byte));
    first >> (u64::BITS - ID_BITS)
}

struct Fields {
    title: Field,
    trail: Field,
    text: Field,
    path: Field,
    id: Field,
}

const ID: &str = "id";

/// Opens the fields by their names, so that an index of an older scratchcrew with other fields is an error.
fn fields(schema: &Schema) -> Result<Fields> {
    let field = |name: &str| schema.get_field(name).with_context(|| format!("the index has no field {name}"));
    Ok(Fields { title: field("title")?, trail: field("trail")?, text: field("text")?, path: field("path")?, id: field(ID)? })
}

fn schema() -> Schema {
    let mut schema = Schema::builder();
    let searched = TextOptions::default().set_stored().set_indexing_options(TextFieldIndexing::default().set_tokenizer(WORDS).set_index_option(IndexRecordOption::WithFreqs));
    for name in ["title", "trail", "text"] {
        schema.add_text_field(name, searched.clone());
    }
    schema.add_text_field("path", STORED);
    schema.add_u64_field(ID, INDEXED | FAST | STORED);
    schema.build()
}

fn words() -> TextAnalyzer {
    TextAnalyzer::builder(SimpleTokenizer::default()).filter(LowerCaser).filter(Stemmer::new(Language::English)).build()
}

fn open(folder: &Path) -> Result<Index> {
    let index = Index::open_in_dir(folder).with_context(|| format!("cannot open the index {}", folder.display()))?;
    index.tokenizers().register(WORDS, words());
    fields(&index.schema())?;
    Ok(index)
}

/// How long a writer waits for the lock of the index, and how often it asks. The lock of the
/// family keeps a second job away, so a busy lock here is a copy of the file of the writer
/// before, which a child of another thread holds until it starts its program.
const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_STEP: Duration = Duration::from_millis(20);

fn writer(index: &Index) -> Result<IndexWriter> {
    let started = Instant::now();
    loop {
        match index.writer_with_num_threads(1, WRITER_BYTES) {
            Err(tantivy::TantivyError::LockFailure(tantivy::directory::error::LockError::LockBusy, _)) if started.elapsed() < LOCK_WAIT => std::thread::sleep(LOCK_STEP),
            other => return other.context("cannot open the index to write"),
        }
    }
}

fn finish(mut writer: IndexWriter) -> Result<()> {
    writer.commit().context("cannot write the index")?;
    writer.wait_merging_threads().context("cannot finish the index")
}

/// True if a folder holds an index that this scratchcrew can read.
pub(crate) fn is_usable(folder: &Path) -> bool {
    open(folder).is_ok()
}

/// Add the pages of a version to the index in a folder, or make the index. Sections that it has already
/// stay as they are. Gives the ids of all sections of the version. Only one job at a time may write.
pub(crate) fn add(folder: &Path, pages: &[Page]) -> Result<BTreeSet<SectionId>> {
    let index = if is_usable(folder) {
        open(folder)?
    } else {
        let index = Index::create_in_dir(folder, schema()).with_context(|| format!("cannot make the index in {}", folder.display()))?;
        index.tokenizers().register(WORDS, words());
        index
    };
    let fields = fields(&index.schema())?;
    let searcher = index.reader().context("cannot read the index")?.searcher();
    let writer = writer(&index)?;
    let mut ids = BTreeSet::new();
    for (page, section) in pages.iter().flat_map(|p| p.sections.iter().map(move |s| (p, s))) {
        let id = id(&page.path, section);
        let is_known = searcher.doc_freq(&Term::from_field_u64(fields.id, id)).context("cannot read the index")? > 0;
        if !ids.insert(id) || is_known {
            continue;
        }
        let mut document = TantivyDocument::default();
        document.add_text(fields.title, section.trail.last().map(String::as_str).unwrap_or_default());
        document.add_text(fields.trail, section.trail.join(" > "));
        document.add_text(fields.text, &section.text);
        document.add_text(fields.path, &page.path);
        document.add_u64(fields.id, id);
        writer.add_document(document).context("cannot add a section to the index")?;
    }
    finish(writer)?;
    Ok(ids)
}

/// Remove sections that no version has any more.
pub(crate) fn remove(folder: &Path, sections: &BTreeSet<SectionId>) -> Result<()> {
    let index = open(folder)?;
    let field = fields(&index.schema())?.id;
    let writer = writer(&index)?;
    for section in sections {
        writer.delete_term(Term::from_field_u64(field, *section));
    }
    finish(writer)
}

/// The sections of an open index that a search covers.
pub(crate) struct Store {
    searcher: Searcher,
    fields: Fields,
    sections: HashSet<SectionId>,
}

/// A section that a search found.
#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub id: SectionId,
    pub trail: String,
    pub text: String,
    pub path: String,
    pub score: f32,
}

impl Store {
    pub(crate) fn open(folder: &Path, sections: HashSet<SectionId>) -> Result<Store> {
        let index = open(folder)?;
        let reader: tantivy::IndexReader = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().context("cannot read the index")?;
        Ok(Store { fields: fields(&index.schema())?, searcher: reader.searcher(), sections })
    }

    fn hit(&self, at: DocAddress, score: f32) -> Result<Hit> {
        let document: TantivyDocument = self.searcher.doc(at).context("cannot read a section of the index")?;
        let text = |field| document.get_first(field).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let id = document.get_first(self.fields.id).and_then(|v| v.as_u64()).unwrap_or_default();
        Ok(Hit { id, trail: text(self.fields.trail), text: text(self.fields.text), path: text(self.fields.path), score })
    }

    pub(crate) fn section(&self, id: SectionId) -> Result<Hit> {
        let wanted = TermQuery::new(Term::from_field_u64(self.fields.id, id), IndexRecordOption::Basic);
        let found = self.searcher.search(&wanted, &DocSetCollector).context("the search in the documentation failed")?;
        let at = found.into_iter().next().filter(|_| self.sections.contains(&id)).context("the documentation has no such section")?;
        self.hit(at, 0.0)
    }

    /// Any of the words, each in the field where it counts most.
    fn query(&self, words: &[String]) -> BooleanQuery {
        let weighted = [(self.fields.title, 1.5), (self.fields.trail, 1.0), (self.fields.text, 1.0)];
        let of_word = |word: &String| -> (Occur, Box<dyn Query>) {
            let each = weighted.iter().map(|(field, weight)| -> Box<dyn Query> {
                Box::new(BoostQuery::new(Box::new(TermQuery::new(Term::from_field_text(*field, word), IndexRecordOption::WithFreqs)), *weight))
            });
            (Occur::Should, Box::new(DisjunctionMaxQuery::with_tie_breaker(each.collect(), 0.3)))
        };
        BooleanQuery::new(words.iter().map(of_word).collect())
    }
}

/// The counts of several indexes as if they were one.
struct Together<'a>(&'a [Store]);

impl Bm25StatisticsProvider for Together<'_> {
    fn total_num_tokens(&self, field: Field) -> tantivy::Result<u64> {
        self.0.iter().map(|s| s.searcher.total_num_tokens(field)).sum()
    }

    fn total_num_docs(&self) -> tantivy::Result<u64> {
        self.0.iter().map(|s| s.searcher.total_num_docs()).sum()
    }

    fn doc_freq(&self, term: &Term) -> tantivy::Result<u64> {
        self.0.iter().map(|s| s.searcher.doc_freq(term)).sum()
    }
}

/// The words of a question as the index holds them, without the empty ones unless nothing else is left.
fn asked(question: &str) -> Vec<String> {
    let of = |text: &str| {
        let (mut words, mut found) = (words(), Vec::new());
        let mut stream = words.token_stream(text);
        while stream.advance() {
            if !found.contains(&stream.token().text) {
                found.push(stream.token().text.clone());
            }
        }
        found
    };
    let full: Vec<&str> = question.split_whitespace().filter(|w| !EMPTY_WORDS.contains(&w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()))).collect();
    let found = of(&full.join(" "));
    if found.is_empty() { of(question) } else { found }
}

/// The best sections of all stores for a question, best first.
pub(crate) fn search(stores: &[Store], question: &str, most: usize) -> Result<Vec<Hit>> {
    let words = asked(question);
    if words.is_empty() || most == 0 {
        return Ok(Vec::new());
    }
    let together = Together(stores);
    let mut hits = Vec::new();
    for store in stores {
        let scoring = EnableScoring::enabled_from_statistics_provider(&together, &store.searcher);
        let sections = store.sections.clone();
        let of_version = FilterCollector::new(ID.to_string(), move |id: SectionId| sections.contains(&id), TopDocs::with_limit(most).order_by_score());
        let found = store
            .searcher
            .search_with_executor(&store.query(&words), &of_version, &tantivy::Executor::single_thread(), scoring)
            .context("the search in the documentation failed")?;
        for (score, address) in found {
            hits.push(store.hit(address, score)?);
        }
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(most);
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn page(path: &str, sections: &[(&str, &str)]) -> Page {
        let sections = sections.iter().map(|(trail, text)| Section { trail: trail.split(" > ").map(String::from).collect(), text: text.to_string() }).collect();
        Page { path: path.into(), sections }
    }

    #[test]
    fn a_writer_waits_for_a_lock_that_a_copy_of_its_file_still_holds() {
        let folder = Folder::new("scratchcrew-docs-lock");
        let first = add(&folder.0, &[page("a.md", &[("A", "one")])]).unwrap();
        let lock = folder.0.join(".tantivy-writer.lock");
        // The search index frees its lock by closing its file. A child that another thread forks
        // in that moment holds a copy of the file until it starts its program, and the lock with it.
        let writes: [(&str, &dyn Fn() -> Result<()>); 3] = [
            ("add", &|| add(&folder.0, &[page("b.md", &[("B", "two")])]).map(drop)),
            ("remove", &|| remove(&folder.0, &first)),
            ("add after a removal", &|| add(&folder.0, &[page("c.md", &[("C", "three")])]).map(drop)),
        ];
        for (name, write) in writes {
            let held = scratchcrew_base::flock::Held::try_take(scratchcrew_base::flock::open(&lock).unwrap()).unwrap().expect("no writer holds the lock");
            let copy = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(held);
            });
            write().unwrap_or_else(|error| panic!("{name}: {error:#}"));
            copy.join().unwrap();
        }
    }

    fn store(folder: &Folder, pages: &[Page]) -> Store {
        let ids = add(&folder.0, pages).unwrap();
        Store::open(&folder.0, ids.into_iter().collect()).unwrap()
    }

    #[test]
    fn a_question_in_plain_words_finds_its_section() {
        let folder = Folder::new("scratchcrew-docs");
        let orders =
            page("orders.md", &[("orders > Pay an order", "Call `pay` with the number of the order."), ("orders > Cancel an order", "A canceled order gives the money back.")]);
        let stores = [store(&folder, &[orders, page("stock.md", &[("stock", "The stock of each shop is counted at night.")])])];
        let hits = search(&stores, "How do I cancel orders?", 2).unwrap();
        assert_eq!((hits[0].trail.as_str(), hits[0].path.as_str()), ("orders > Cancel an order", "orders.md"));
        assert_eq!(stores[0].section(hits[0].id).unwrap().text, hits[0].text);
        assert!(stores[0].section(7).is_err());
        assert!(search(&stores, "?!", 2).unwrap().is_empty());
        assert!(!search(&stores, "how to use the", 2).unwrap().is_empty(), "empty words count if nothing else is left");
    }

    #[test]
    fn versions_share_the_sections_that_did_not_change() {
        let folder = Folder::new("scratchcrew-docs");
        let book = |ship: &str| page("book.md", &[("Pay", "An order is paid with a card."), ("Ship", ship)]);
        let first = add(&folder.0, &[book("An order leaves by train.")]).unwrap();
        let second = add(&folder.0, &[book("An order leaves by plane.")]).unwrap();
        let found = |sections: &BTreeSet<SectionId>| {
            let store = [Store::open(&folder.0, sections.iter().copied().collect()).unwrap()];
            assert_eq!(store[0].searcher.num_docs(), 3, "the section that is the same is there once");
            search(&store, "order train plane card", 9).unwrap().into_iter().map(|h| h.text).collect::<BTreeSet<_>>()
        };
        assert_eq!(found(&first), ["An order is paid with a card.", "An order leaves by train."].map(String::from).into());
        assert_eq!(found(&second), ["An order is paid with a card.", "An order leaves by plane."].map(String::from).into());
        let (only_first, both) = (first.difference(&second).copied().collect::<BTreeSet<_>>(), first.intersection(&second).copied().collect::<Vec<_>>());
        remove(&folder.0, &only_first).unwrap();
        let left = Store::open(&folder.0, first.iter().copied().collect()).unwrap();
        assert!(only_first.iter().all(|id| left.section(*id).is_err()) && both.len() == 1 && left.section(both[0]).is_ok());
    }

    #[test]
    fn a_word_counts_by_how_rare_it_is_in_all_stores() {
        // "order" is rare in the second store alone, but common in both together.
        let (one, two) = (Folder::new("scratchcrew-docs"), Folder::new("scratchcrew-docs"));
        let shop: Vec<Page> = (0..30)
            .map(|n| page(&format!("{n}.md"), &[("shop", &format!("order number {n} of the shop"))]))
            .chain([page("refund.md", &[("shop", "refund of one order")])])
            .collect();
        let stores = [store(&one, &shop), store(&two, &[page("a.md", &[("ship", "order of the lanes")]), page("b.md", &[("ship", "lights at night")])])];
        let hits = search(&stores, "order refund", 3).unwrap();
        assert_eq!(hits[0].text, "refund of one order");
    }
}
