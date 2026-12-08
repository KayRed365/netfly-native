/**
 * Lecture native : torrent + piste audio externe.
 *
 * Cas visé : une vidéo 4K VO venue d'un torrent, avec la piste VF extraite
 * d'un hébergeur (Uqload, Ansembed). Rien n'est réencodé : le lecteur natif
 * mixe les deux flux à la lecture.
 *
 *  - Windows / Linux / macOS : mpv, via `play_with_audio` (`--audio-file`,
 *    `--audio-delay`, `--sub-file`).
 *  - Android : ExoPlayer, via le plugin Kotlin PlayerPlugin, qui assemble un
 *    MergingMediaSource (vidéo + audio) exactement de la même façon.
 */
import { invoke } from '@tauri-apps/api/core';

export interface PlaybackRequest {
  /** URL vidéo : flux torrent local, HLS, MP4, ou chemin de fichier absolu. */
  url: string;
  /** Piste audio séparée (VF extraite, par exemple). */
  audioUrl?: string;
  /** Correction de synchro labiale, en millisecondes (-30000 à 30000). */
  audioDelayMs?: number;
  subtitleUrl?: string;
  title?: string;
  /** Bureau : piste audio intégrée à jouer (1 = première), sans audio externe. */
  audioTrack?: number;
  /** Bureau : nombre de pistes audio déjà dans la vidéo (sert à viser la piste externe). */
  embeddedAudioCount?: number;
}

/** Une piste audio d'un flux, telle que renvoyée par `probe_audio_tracks`. */
export interface AudioTrackInfo {
  aid: number;
  language?: string | null;
  title?: string | null;
  codec?: string | null;
  channels?: number | null;
  default: boolean;
}

export async function nativePlatform(): Promise<string> {
  try {
    return await invoke<string>('native_platform');
  } catch {
    return 'web';
  }
}

/** Liste les pistes audio d'un flux (langue, codec, canaux). Bureau uniquement. */
export async function probeAudioTracks(url: string): Promise<AudioTrackInfo[]> {
  return invoke<AudioTrackInfo[]>('probe_audio_tracks', { url });
}

/** Ajoute un magnet / .torrent et renvoie l'URL de flux lisible tout de suite. */
export async function addTorrent(source: string) {
  return invoke<{
    id: string;
    name?: string | null;
    output_dir: string;
    already_managed: boolean;
    stream_url: string;
  }>('torrent_add', { source });
}

/** URL d'un autre fichier du même torrent (épisode n d'un pack, par exemple). */
export async function torrentStreamUrl(id: string, fileIndex: number) {
  return invoke<string>('torrent_stream_url', { id, fileIndex });
}

/** Lance la lecture dans le lecteur natif de la plateforme. */
export async function playNative(req: PlaybackRequest): Promise<void> {
  const platform = await nativePlatform();
  if (platform === 'android') {
    await invoke('plugin:netflyplayer|play', {
      url: req.url,
      audioUrl: req.audioUrl ?? null,
      audioDelayMs: req.audioDelayMs ?? 0,
      subtitleUrl: req.subtitleUrl ?? null,
      title: req.title ?? null,
    });
    return;
  }
  await invoke('play_with_audio', {
    req: {
      url: req.url,
      audio_url: req.audioUrl ?? null,
      audio_delay_ms: req.audioDelayMs ?? null,
      subtitle_url: req.subtitleUrl ?? null,
      title: req.title ?? null,
      audio_track: req.audioTrack ?? null,
      embedded_audio_count: req.embeddedAudioCount ?? null,
    },
  });
}

/** Raccourci : ajoute le torrent puis lit son fichier 0 avec l'audio donné. */
export async function playTorrent(source: string, opts: Omit<PlaybackRequest, 'url'> = {}) {
  const t = await addTorrent(source);
  await playNative({ ...opts, url: t.stream_url, title: opts.title ?? t.name ?? undefined });
  return t;
}
