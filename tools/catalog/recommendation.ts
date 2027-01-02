/** Intent provided by an internal caller independently of the reader's query. */
export interface BookSearchOptions {
  /** Allow a whole unqualified genre request to describe fiction to the semantic model. */
  readonly recommend?: boolean;
  /** Allow a complete, short series posting to supply siblings in any order. */
  readonly siblings?: boolean;
  /** Follow a confirmed title and author without treating their names as a plot. */
  readonly related?: boolean;
}

/**
 * Read the optional service-binding argument separately from all search text.
 * Only an explicit request can change the query. A stale or malformed caller
 * still gets an ordinary search, as does a request with unfamiliar wording.
 */
export function recommendationText(text: string, options: unknown): string {
  if (
    !options ||
    typeof options !== "object" ||
    Array.isArray(options) ||
    !("recommend" in options) ||
    options.recommend !== true ||
    !Object.hasOwn(options, "recommend") ||
    Object.keys(options).length !== 1
  )
    return text;
  return describeTheme(text)?.query ?? text;
}

/** A whole theme that can be expressed as a short plot for the semantic index. */
export interface Theme {
  /** Free text for a single search. Only the reader's original theme is displayed. */
  readonly query: string;
  /** Evidence for each half of the combination in book metadata, excluding credits. */
  readonly concepts: readonly [RegExp, RegExp];
  /** Direct evidence of a reader following, stronger than a broad genre match. */
  readonly following?: RegExp;
  /** Nonfiction reference works that can share all the words in a fiction request. */
  readonly reference?: RegExp;
  /** Prefer catalog list evidence or broader recognition without requiring it. */
  readonly reception?: "sales" | "popular";
}

/** Evidence of science fiction even when a catalog record lists only a subgenre. */
const SCIENCE_FICTION =
  /\b(?:science[- ]fiction|sci[- ]?fi|cyberpunk|space opera|dystopi(?:a|an)|time travel|interstellar)\b/i;

/** A following refers to a work's reception, distinct from a cult in its plot. */
const FOLLOWING = /\bcult[- ](?:classics?|following|status|favou?rite|novel)\b/i;

/** Broader signs of an established work. Names and bylines are excluded when scoring. */
const CLASSIC = /\b(?:classics?|(?:hugo|nebula) awards?|masterpiece|seminal|groundbreaking)\b/i;

/** Film guides frequently outrank novels for the same short science fiction description. */
const FILM_GUIDE =
  /\b(?:filmbooks?|(?:film|movie|cinema) (?:books?|guides?|companions?)|(?:films|movies) of|(?:sci[- ]?fi|science fiction) (?:films?|movies?|cinema)|(?:guides?|companion) to .{0,50}(?:films?|movies?|cinema))\b/i;

/** The narrower tone in a request for space satire. */
const SATIRE = /^(?:snarky|sarcastic|satire|satirical|wry|sardonic)$/;

/** Humorous fiction and satire, distinct from a book whose medium is comics. */
const HUMOR =
  /\b(?:humou?r(?:ous)?|satir(?:e|ical)|comed(?:y|ic)|sarcastic|snarky|hilarious|funny|comic (?:novel|science fiction)|witty)\b/i;

/** Settings and conflicts typical of space opera, including more specific catalog subjects. */
const SPACE =
  /\b(?:space[- ]opera|galactic|galaxy|empires?|interstellar (?:war|conflict)|interplanetary|starships?|space (?:warfare|colonies|travel)|alien civilizations?)\b/i;

/** Political conflict can appear in the synopsis even without a matching subject. */
const POLITICS = /\b(?:politic\w*|intrigue|empire|diploma\w*|throne|kingdom|ambassadors?)\b/i;

/** Magic and mythical creatures are common in descriptions without subject headings. */
const FANTASY = /\b(?:fantasy|magic\w*|sorcer\w*|dragons?|wizards?|witch\w*)\b/i;

/**
 * Match a complete genre, retaining its setting or subgenre in both retrieval and scoring.
 * A two-word category can otherwise be a perfect *title* hit. Never interpolate user
 * terms here. Unknown modifiers, explicit titles and search expressions stay literal.
 */
function genreRequest(genre: string): Theme | undefined {
  const name = genre
    .replace(/ (?:books?|novels?)$/, "")
    .replace(/\bspace[- ]operas?\b/g, "space opera");
  if (
    /^(?:(?:martian|mars) (?:space opera|scifi)|(?:space opera|scifi) (?:set )?on mars)$/.test(name)
  )
    return {
      query:
        "an epic science fiction novel about Martian colonists and revolution against a brutal society on Mars",
      concepts: [
        /\b(?:science[- ]fiction|sci[- ]?fi|space opera|futuristic|dystopi(?:a|an)|terraforming|interplanetary)\b/i,
        /\b(?:mars|martians?|red planet)\b/i,
      ],
    };
  if (/^(?:military|naval) (?:space opera|scifi)$/.test(name))
    return {
      query:
        "a military space opera novel about interstellar war, soldiers and the future of humanity",
      concepts: [SPACE, /\b(?:military|war(?:fare)?|soldiers?|navy|fleet|marines?)\b/i],
    };
  if (/^political (?:space opera|scifi)$/.test(name))
    return {
      query:
        "a space opera novel about political intrigue and diplomacy among interstellar empires",
      concepts: [SPACE, POLITICS],
    };
  if (/^(?:(?:epic|galactic|classic|scifi) )?space opera$/.test(name))
    return {
      query: "a Hugo award winning space opera novel of interstellar war and galactic politics",
      concepts: [SCIENCE_FICTION, SPACE],
    };
  if (/^first[- ]contact(?: scifi| space opera)?$/.test(name))
    return {
      query: "a science fiction novel about humans making first contact with an alien species",
      concepts: [
        SCIENCE_FICTION,
        /\b(?:first contact|aliens?|extraterrestrials?|alien contact)\b/i,
      ],
    };
  if (/^alien invasion(?: scifi| thriller)?$/.test(name))
    return {
      query:
        "a science fiction novel about an alien invasion of Earth and humanity fighting for survival",
      concepts: [SCIENCE_FICTION, /\b(?:inva(?:sion|de\w*)|attack\w*|conquest|occup\w*)\b/i],
    };
  if (name === "cyberpunk" || name === "cyberpunk scifi")
    return {
      query:
        "a classic cyberpunk science fiction novel about hackers, corporations and virtual reality",
      concepts: [SCIENCE_FICTION, /\b(?:cyberpunk|hackers?|cyberspace|virtual reality)\b/i],
    };
  if (name === "scifi")
    return {
      query: "a Hugo Award winning science fiction novel about the future, technology and humanity",
      concepts: [
        SCIENCE_FICTION,
        /\b(?:future|technology|aliens?|artificial intelligence|space)\b/i,
      ],
    };
  if (/^(?:epic|high) fantasy$/.test(name))
    return {
      query:
        "the first book of an epic fantasy series about magic, dragons, and a struggle for the throne",
      concepts: [FANTASY, /\b(?:epic|quest|throne|kingdoms?|dragons?)\b/i],
    };
  if (name === "political fantasy")
    return {
      query:
        "a fantasy novel about intrigue, betrayal and a struggle for the throne in a magical kingdom",
      concepts: [FANTASY, POLITICS],
    };
  if (name === "urban fantasy")
    return {
      query: "an urban fantasy novel about supernatural creatures and magic in a modern city",
      concepts: [FANTASY, /\b(?:urban|cities|city|modern|contemporary)\b/i],
    };
  if (/^sword (?:and|&) sorcery(?: fantasy)?$/.test(name))
    return {
      query: "a classic fantasy adventure novel of sword and sorcery about heroes and dark magic",
      concepts: [FANTASY, /\b(?:swords?|warriors?|heroes|heroic|adventure)\b/i],
    };
  if (name === "gothic horror")
    return {
      query: "a gothic horror novel of haunting secrets in an old mansion",
      concepts: [/\b(?:horror|ghosts?|haunt\w*)\b/i, /\b(?:gothic|mansions?|estate|castle)\b/i],
    };
  if (name === "historical romance")
    return {
      query: "a historical romance novel about falling in love and forbidden courtship",
      concepts: [
        /\b(?:historical|regency|victorian)\b/i,
        /\b(?:romance|romantic|love|courtship)\b/i,
      ],
      reference: /\bhistory and criticism\b/i,
    };
  if (name === "murder mystery" || name === "murder mysteries")
    return {
      query: "a mystery novel about a detective solving a murder and uncovering secrets",
      concepts: [
        /\b(?:myster(?:y|ies)|detective\w*|sleuth\w*)\b/i,
        /\b(?:murder\w*|killer|homicide)\b/i,
      ],
    };
  return undefined;
}

/**
 * Accept a short subject followed by a genre only when the reader also
 * asked about popularity. A plain title ending in "fiction" stays literal.
 * Both search and evidence expressions use only bounded ASCII words.
 * Never pass through punctuation, operators, field names or author clauses.
 */
function category(subject: string): Theme | undefined {
  const words = subject.replace(/ (?:books?|novels?)$/, "").split(" ");
  if (words.length < 2 || words.length > 4) return undefined;
  if (words.some((word) => !/^[a-z]{3,24}$/.test(word) || /^(?:and|not|the)$/.test(word)))
    return undefined;
  const genre = words.pop()!;
  if (
    !/^(?:thrillers?|mystery|mysteries|suspense|romance|horror|fantasy|fiction|nonfiction|drama|adventure|memoirs?|biography|history|scifi)$/.test(
      genre,
    )
  )
    return undefined;
  const label = genre === "scifi" ? "science fiction" : genre.replace(/ies$/, "y");
  const spelling = label.endsWith("y")
    ? label.slice(0, -1) + "(?:y|ies)"
    : label.replace(/s$/, "") + "s?";
  const fiction = !/^(?:nonfiction|memoirs?|biography|history)$/.test(genre);
  return {
    query: "a " + words.join(" ") + " " + label + (fiction ? " novel" : " book"),
    concepts: [
      new RegExp("\\b(?:" + words.join("|") + ")s?\\b", "i"),
      new RegExp("\\b" + spelling + "\\b", "i"),
    ],
  };
}

/**
 * A popularity request modifies the entire genre. A space in "best seller"
 * otherwise makes collections titled "Best Sellers" stronger than the plot.
 * Strip it only for a recognized whole genre, preserving the reader's
 * literal text for authors, titles, identifiers and structured queries.
 */
export function describeTheme(theme: string): Theme | undefined {
  if (/\b(?:AND|OR|NOT)\b/.test(theme)) return;
  const key = theme.trim().toLowerCase().replace(/\s+/g, " ").replace(/[‐‑]/g, "-");
  const genre = key.replace(/\b(?:sci[- ]?fi|science[- ]fiction)\b/g, "scifi");
  const prefix = /^(best[- ]?sell(?:ers?|ing)|popular) /.exec(genre);
  const suffix = / best[- ]?sellers?$/.exec(genre);
  if (!prefix && !suffix) return story(genre);
  const subject = prefix ? genre.slice(prefix[0].length) : genre.slice(0, suffix!.index);
  const idea = story(subject) ?? category(subject);
  if (!idea) return undefined;
  const reception = prefix?.[1] === "popular" ? "popular" : "sales";
  return {
    ...idea,
    reception,
    query: idea.query.replace(/^an? /, reception === "sales" ? "a bestselling " : "a popular "),
  };
}

/** Complete, known phrases only. Never interpolate untrusted terms into the expansion. */
function story(genre: string): Theme | undefined {
  const cult =
    /^(?:cult(?:[- ]classics?)? scifi|scifi cult[- ]classics?|cult scifi classics?)$/.test(genre);
  if (cult || /^(?:classics? scifi|scifi classics?)$/.test(genre))
    return {
      query: `a ${cult ? "cult " : ""}classic science fiction novel exploring alien worlds and dystopian technology`,
      concepts: [SCIENCE_FICTION, CLASSIC],
      ...(cult ? { following: FOLLOWING } : {}),
      reference: FILM_GUIDE,
    };
  const words = genre
    .replace(/\b(?:scifi|space (?:travel|opera|adventures?))\b/g, "space")
    .split(" ");
  if (
    genre === "romantasy" ||
    (words.length === 2 && words.includes("fantasy") && words.includes("romance"))
  )
    return {
      query: "a fantasy romance novel involving magic, falling in love and forbidden love",
      concepts: [/\b(?:fantasy|magic|magical)\b/i, /\b(?:romance|romantic|love)\b/i],
    };
  const fiction = genreRequest(genre);
  if (fiction) return fiction;
  if (words.length !== 2) return undefined;
  if (
    words.some((word) => /^co[sz]y$/.test(word)) &&
    words.some((word) => /^myster(?:y|ies)$/.test(word))
  )
    return {
      query: "a cozy mystery novel about an amateur sleuth solving a murder in a small town",
      concepts: [
        /\b(?:cosy|cozy|amateur sleuth|small town)\b/i,
        /\b(?:myster(?:y|ies)|murder|detectives?)\b/i,
      ],
    };
  if (!words.includes("space")) return undefined;
  const satire = words.some((word) => SATIRE.test(word));
  if (
    !satire &&
    !words.some((word) =>
      /^(?:funny|humou?r(?:ous)?|comedy|comic|comedic|witty|hilarious|absurd)$/.test(word),
    )
  )
    return undefined;
  return {
    query: `a humorous science fiction comedy about a ${satire ? "sarcastic and absurd" : "comic"} space voyage across the galaxy`,
    concepts: [
      /\b(?:science fiction|sci-fi|outer space|space (?:opera|flight|travel)|interstellar|interplanetary|galaxy|spaceships?)\b/i,
      HUMOR,
    ],
  };
}
