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

/** The `UserAudiobook` fields a personal-state read takes. */
export const PERSONAL_FIELDS =
  "id currentOverallOffsetMs currentOverallOffsetMsRecordedAt finishedAt userReview { rating review createdAt }";

/** `PERSONAL_LIBRARY_PAGE` operation document: a full personal-state read. */
export const PERSONAL_LIBRARY_PAGE = `
query BookclerkPersonalLibrary($page: Int!, $pageSize: Int!) {
  currentUserAudiobooks(
    page: $page
    pageSize: $pageSize
    sort: TITLE_A_Z
    clientCapabilities: [CHIRP_AUDIO]
  ) {
    ${PERSONAL_FIELDS}
    audiobook { id durationMs }
  }
}
`;

/** `UPDATE_POSITION` operation document, as the app sends it. */
export const UPDATE_POSITION = `
mutation BookclerkUpdatePosition(
  $audiobookId: ID!
  $currentOverallOffsetMs: Int!
  $recordedAt: String!
  $reason: String!
  $allowUnmarkingBookAsFinished: Boolean
) {
  updateUserAudiobookPosition(
    audiobookId: $audiobookId
    currentOverallOffsetMs: $currentOverallOffsetMs
    recordedAt: $recordedAt
    reason: $reason
    allowUnmarkingBookAsFinished: $allowUnmarkingBookAsFinished
  ) {
    userAudiobook { id }
  }
}
`;

/** `MARK_FINISHED` operation document. */
export const MARK_FINISHED = `
mutation BookclerkMarkFinished($id: ID!) {
  markAudiobookFinished(id: $id) { userAudiobook { id finishedAt } }
}
`;

/** `MARK_UNFINISHED` operation document. */
export const MARK_UNFINISHED = `
mutation BookclerkMarkUnfinished($id: ID!) {
  markAudiobookUnfinished(id: $id) { userAudiobook { id finishedAt } }
}
`;

/** `POST_REVIEW` operation document: saves the rating and review together. */
export const POST_REVIEW = `
mutation BookclerkPostReview($audiobookId: ID!, $rating: Int, $review: String) {
  postUserReview(audiobookId: $audiobookId, rating: $rating, review: $review) {
    errors
    userReview { id rating review }
  }
}
`;

/** `DELETE_REVIEW` operation document: removes the rating and review. */
export const DELETE_REVIEW = `
mutation BookclerkDeleteReview($audiobookId: ID!) {
  deleteUserReview(audiobookId: $audiobookId) { errors }
}
`;
