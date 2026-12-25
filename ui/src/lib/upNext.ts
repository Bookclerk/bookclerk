/**
 * The books a listener put up next: one list, kept on the server, that
 * both players and every Play next button share.
 *
 * @module
 */
import { useSyncExternalStore } from "react";
import type { WorkSummary } from "@/lib/api";
import { fetchQueue, putQueue } from "@/lib/playback";

/** Most books that can be up next. */
export const MAX_UP_NEXT = 50;

/** The routes the list is read and written with. */
export interface UpNextDeps {
  /**
   * Reads the list.
   *
   * @returns The books, the next one first.
   */
  read(): Promise<WorkSummary[]>;
  /**
   * Stores the whole list.
   *
   * @param ids - The work ids, the next one first.
   * @returns The books as stored.
   */
  write(ids: readonly string[]): Promise<WorkSummary[]>;
}

/**
 * Work ids with one of them moved or added.
 *
 * @param ids - The list.
 * @param id - The work.
 * @param to - The place it takes in the list without it; kept in range.
 * @returns The new list, no longer than {@link MAX_UP_NEXT}.
 */
export function placed(ids: readonly string[], id: string, to: number): string[] {
  const rest = ids.filter((other) => other !== id);
  const at = Math.min(rest.length, Math.max(0, to));
  return [...rest.slice(0, at), id, ...rest.slice(at)].slice(0, MAX_UP_NEXT);
}

/**
 * The shared list. Changes are sent one after another, each made to the
 * list the one before left, so two quick presses never undo each other.
 */
export class UpNext {
  /** The books; `null` until first read. Replaced, never mutated. */
  works: WorkSummary[] | null = null;
  /** The routes. */
  private readonly deps: UpNextDeps;
  /** Who is told when the list changes. */
  private readonly listeners = new Set<() => void>();
  /** Settles when the last change asked for is stored. */
  private last: Promise<unknown> = Promise.resolve();
  /** Changes asked for and not yet answered; their answers are the newest list. */
  private underway = 0;
  /** Counts reads, changes and sign-outs, so an older answer never replaces a newer list. */
  private asked = 0;
  /** Counts sign-outs, so a change asked for before one is never stored after it. */
  private listener = 0;

  /**
   * An empty list that reads nothing until asked.
   *
   * @param deps - The routes.
   */
  constructor(deps: UpNextDeps) {
    this.deps = deps;
  }

  /**
   * Listens for changes.
   *
   * @param listener - Called after each.
   * @returns Stops listening.
   */
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  /**
   * Shows a list.
   *
   * @param works - The books.
   */
  private show(works: WorkSummary[] | null): void {
    this.works = works;
    for (const listener of this.listeners) listener();
  }

  /**
   * Reads the list again. A failed read keeps what is shown, and so does
   * one that a change overlaps: the change's own answer is newer.
   */
  async refresh(): Promise<void> {
    if (this.underway > 0) return;
    try {
      await this.read();
    } catch {
      // The next change or read says so if it matters.
    }
  }

  /**
   * Reads the list as it is stored once the changes asked for are.
   *
   * @returns The books, the next one first. Rejects with what the route
   *   threw.
   */
  async read(): Promise<WorkSummary[]> {
    while (this.underway > 0) await this.last;
    this.asked += 1;
    const mine = this.asked;
    const works = await this.deps.read();
    if (mine === this.asked) this.show(works);
    return works;
  }

  /**
   * Forgets the list, when somebody else signs in, and drops the changes
   * not yet sent: they were made to this listener's list.
   */
  forget(): void {
    this.listener += 1;
    this.asked += 1;
    this.show(null);
  }

  /**
   * Changes the list, from the one stored now. A change that leaves it as
   * it is stores nothing, and so does one overtaken by a sign-out.
   *
   * @param change - Gives the new work ids for the current ones.
   * @returns Resolves once stored; rejects with what the route threw.
   */
  private change(change: (ids: string[]) => string[]): Promise<void> {
    this.underway += 1;
    const { listener } = this;
    const run = async () => {
      if (listener !== this.listener) return;
      this.asked += 1;
      const mine = this.asked;
      // Another device may have changed the list since it was read here.
      const now = await this.deps.read();
      // The write would go out as whoever is signed in by now.
      if (listener !== this.listener) return;
      const before = now.map((work) => work.id);
      const after = change(before);
      const same = after.length === before.length && after.every((id, at) => id === before[at]);
      const works = same ? now : await this.deps.write(after);
      if (mine === this.asked) this.show(works);
    };
    const done = this.last.then(run).finally(() => {
      this.underway -= 1;
    });
    this.last = done.catch(() => {});
    return done;
  }

  /**
   * Puts a book at the front.
   *
   * @param workId - The book.
   * @returns Resolves once stored.
   */
  playNext(workId: string): Promise<void> {
    return this.change((ids) => placed(ids, workId, 0));
  }

  /**
   * Moves a book in the list; one that is not in it is left out.
   *
   * @param workId - The book.
   * @param to - Its new place, from 0.
   * @returns Resolves once stored.
   */
  move(workId: string, to: number): Promise<void> {
    return this.change((ids) => (ids.includes(workId) ? placed(ids, workId, to) : ids));
  }

  /**
   * Takes a book out.
   *
   * @param workId - The book.
   * @returns Resolves once stored.
   */
  remove(workId: string): Promise<void> {
    return this.change((ids) => ids.filter((id) => id !== workId));
  }
}

/** The page's list. */
export const upNext = new UpNext({ read: fetchQueue, write: putQueue });

/**
 * The books up next, re-rendering the caller when they change.
 *
 * @returns The books; `null` until read.
 */
export function useUpNext(): WorkSummary[] | null {
  return useSyncExternalStore(upNext.subscribe, () => upNext.works);
}
