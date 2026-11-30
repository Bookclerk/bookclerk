/**
 * The GraphQL documents the guest sends, word for word the ones the Rust
 * guest sent, so Chirp sees the same client.
 */

/** `SIGN_IN` operation document. */
export const SIGN_IN = `
mutation signIn($email: String!, $password: String!) {
  signIn(email: $email, password: $password) {
    user { id token webToken email }
  }
}
`;

/** `LIBRARY_PAGE` operation document. */
export const LIBRARY_PAGE = `
query AndroidCurrentUserAudiobooks($page: Int!, $pageSize: Int!) {
  currentUserAudiobooks(
    page: $page
    pageSize: $pageSize
    sort: TITLE_A_Z
    clientCapabilities: [CHIRP_AUDIO]
  ) {
    id
    archived
    playable
    audiobook {
      id
      displayTitle
      subTitle
      displayAuthors
      displayNarrators
      durationMs
      abridged
      publisher
      releasedOn
      coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 700)
      description
    }
  }
}
`;

/** `SINGLE_AUDIOBOOK` operation document. */
export const SINGLE_AUDIOBOOK = `
query AndroidSingleAudiobook($id: ID!) {
  audiobook(id: $id, clientCapabilities: [CHIRP_AUDIO]) {
    id
    displayTitle
    coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 700)
    tracks {
      id
      mediaUrl
      chapterNumber
      partNumber
      durationMs
      offsetFromBookStartMs
      displayName
    }
    displayAuthors
    displayNarrators
    durationMs
    abridged
    publisher
    releasedOn
    subTitle
  }
}
`;

/** `CATALOG_SEARCH` operation document. */
export const CATALOG_SEARCH = `
query BookclerkCatalogSearch($query: String!, $page: Int!, $pageSize: Int!) {
  audiobooks(query: $query, page: $page, pageSize: $pageSize) {
    totalCount
    objects {
      ... on Audiobook {
        id
        displayTitle
        subTitle
        displayAuthors
        displayNarrators
        url
        coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
        durationMs
        description
        publisher
        releasedOn
        language
        abridged
        promotedTags { displayName }
        seriesAudiobook {
          number
          displayNumber
          series { id name slug }
        }
      }
    }
  }
}
`;

/** `AUDIOBOOK_DETAIL` operation document. */
export const AUDIOBOOK_DETAIL = `
query BookclerkAudiobookDetail($id: ID!) {
  audiobook(id: $id) {
    id
    displayTitle
    subTitle
    displayAuthors
    displayNarrators
    url
    coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
    durationMs
    description
    publisher
    releasedOn
    language
    abridged
    sampleUrl
    promotedTags { displayName }
    seriesAudiobook {
      number
      displayNumber
      series { id name slug }
    }
  }
}
`;

/** `RELATED_AUDIOBOOKS` operation document. */
export const RELATED_AUDIOBOOKS = `
query BookclerkRelatedAudiobooks($id: ID!) {
  audiobook(id: $id) {
    id
    displayTitle
    displayAuthors
    displayNarrators
    relatedAudiobooks {
      id
      displayTitle
      displayAuthors
      displayNarrators
      url
      coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
      language
      abridged
      promotedTags { displayName }
      seriesAudiobook {
        number
        displayNumber
        series { id name slug }
      }
    }
    seriesAudiobook {
      number
      displayNumber
      series { id name slug }
    }
  }
}
`;

/** `SERIES_AUDIOBOOKS` operation document. */
export const SERIES_AUDIOBOOKS = `
query BookclerkSeriesAudiobooks($slug: String!) {
  series(slug: $slug) {
    id
    name
    slug
    paginatedAudiobooks(hideUnpromotable: true) {
      totalCount
      objects {
        ... on Audiobook {
          id
          displayTitle
          displayAuthors
          displayNarrators
          url
          coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
          language
          abridged
          promotedTags { displayName }
          seriesAudiobook {
            number
            displayNumber
            series { id name slug }
          }
        }
      }
    }
  }
}
`;

/** `AUTHOR_SUMMARY` operation document. */
export const AUTHOR_SUMMARY = `
query BookclerkAuthorSummary($slug: String!) {
  author(slug: $slug) {
    id
    name
    slug
    summaryAudiobooks {
      id
      displayTitle
      displayAuthors
      displayNarrators
      url
      coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
      language
      abridged
      promotedTags { displayName }
      seriesAudiobook {
        number
        displayNumber
        series { id name slug }
      }
    }
  }
}
`;

/** `TYPEAHEAD` operation document. */
export const TYPEAHEAD = `
query BookclerkTypeahead($searchTerm: String!) {
  typeahead(searchTerm: $searchTerm) {
    audiobooks {
      id
      displayTitle
      subTitle
      displayAuthors
      displayNarrators
      url
      coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
      durationMs
      publisher
      releasedOn
      language
      abridged
      promotedTags { displayName }
      seriesAudiobook {
        number
        displayNumber
        series { id name slug }
      }
    }
    authors { id name slug }
  }
}
`;

/** `TOP_DEALS` operation document. */
export const TOP_DEALS = `
query BookclerkTopDeals($count: Int!) {
  topDealsAudiobooks(count: $count) {
    id
    displayTitle
    displayAuthors
    displayNarrators
    url
    coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
    language
    abridged
    promotedTags { displayName }
    seriesAudiobook {
      number
      displayNumber
      series { id name slug }
    }
  }
}
`;

/** `FREE_DEALS` operation document. */
export const FREE_DEALS = `
query BookclerkFreeDeals {
  freeDeals {
    id
    displayTitle
    displayAuthors
    displayNarrators
    url
    coverUrl: optimizedCoverUrl(format: "f_jpg", quality: "q_auto:eco", sizePixels: 200)
    language
    abridged
    promotedTags { displayName }
    seriesAudiobook {
      number
      displayNumber
      series { id name slug }
    }
  }
}
`;

/** Fields of a product's current pricing, selected per aliased title. */
export const PRICING_FIELDS =
  "id discountPrice discountedPriceCents listingPrice isFreeListing hotDeal purchaseUrl salableInCurrentCountry savingsPercent showListingPrice";
