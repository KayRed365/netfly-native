package com.lagradost.cloudstream3;

/**
 * Desktop mock of CloudStream's TvType enum. Constant names and order mirror
 * upstream so a .cs3 that stores an ordinal still resolves the right value.
 */
public enum TvType {
    Movie,
    AnimeMovie,
    TvSeries,
    Cartoon,
    Anime,
    OVA,
    Torrent,
    Documentary,
    AsianDrama,
    Live,
    NSFW,
    Others,
    Music,
    AudioBook,
    CustomMedia,
    Audio,
    Podcast
}
