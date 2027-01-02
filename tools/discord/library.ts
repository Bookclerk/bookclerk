// One library's connection, a Durable Object named by the library id.
//
// The library opened the WebSocket, so it needs no public address. The
// object hibernates between messages and Cloudflare answers the library's
// heartbeat without waking it. A question from Discord is stored under a
// random nonce with the token that answers it, sent down the socket, and
// forgotten when the library answers or ANSWER_MS has passed.

import { DurableObject } from "cloudflare:workers";

import { inTime } from "./answers.ts";
import { editAnswer, postMessage } from "./discord.ts";
import { allowed, type Env } from "./env.ts";
import {
  parseFrame,
  PING,
  PONG,
  PROTOCOL,
  type Answer,
  type FromLibrary,
  type Question,
  type RequestRefusal,
  type ToLibrary,
} from "./frames.ts";
import { encodeBase64Url, sha256 } from "./library-key.ts";
import {
  addedMessage,
  booksMessage,
  linkedMessage,
  message,
  refusedMessage,
  TEXT,
  type Message,
} from "./render.ts";
import { pricingMessage } from "./render-offers.ts";
import { sharedLibraryBooks, localAccess } from "./render-books.ts";
import { Routing } from "./routing.ts";

/** How long a library has to answer a question, in milliseconds. */
export const ANSWER_MS = 20_000;

/** Maximum time to check a private reply against the routing database, in ms. */
const CHECK_MS = 4000;

/** Most questions waiting for one library. */
export const MAX_WAITING = 64;

/** Most sockets one library holds: one per node that runs the plugin. */
export const MAX_SOCKETS = 8;

/** Most notices kept for a library that is offline. */
export const MAX_NOTICES = 200;

/** Most finished posts remembered, so that none is posted twice. */
export const MAX_POSTED = 100;

/** Storage key of the hashes of the last posts. */
const POSTED = "posted";

/** Storage key of the library's id. */
const ID = "id";

/** Storage key prefix of a waiting question. */
const WAITING = "waiting:";

/** Storage key prefix of a kept notice. */
const NOTICE = "notice:";

/** Where to put the answer to a question. */
export interface Asked {
  /** False when this server cannot show embedded cards. */
  readonly cards?: boolean;
  /** The Discord application. */
  readonly application: string;
  /** The interaction's token, a credential for 15 minutes. */
  readonly token: string;
  /** Discord id of the person asking. */
  readonly user: string;
  /** The question. */
  readonly question: Exclude<Question, { kind: "tastes" | "suits" }>;
  /** For a link or a pairing, the id of the waiting request it settles. */
  readonly request?: string;
  /** Only shared book lookups use the public metadata projection. */
  readonly shared?: boolean;
  /** Reply to a private price button without rendering the work again. */
  readonly pricing?: true;
  /** For a linked lookup, the agreement selected at routing. */
  readonly agreement?: string;
}

/**
 * What is kept of a question while it waits: what its answer settles. The
 * words of a search and a person's name are sent on and never stored.
 */
type Pending =
  | { readonly kind: "search" | "recommend" | "detail" | "wish" | "link" }
  | { readonly kind: "pair"; readonly guild: string };

/** Pair and link establish access. All other pending requests depend on a live link. */
function needsLink(question: Pending): boolean {
  return question.kind !== "pair" && question.kind !== "link";
}

/** A question waiting for its answer. */
interface Waiting extends Omit<Asked, "question"> {
  /** What its answer settles. */
  readonly question: Pending;
  /** When it was asked, Unix milliseconds. */
  readonly asked: number;
  /** When it is given up, Unix milliseconds. */
  readonly until: number;
}

/** Search may return to the Worker for a list or directly settle a single book. */
export type Exchanged = Extract<Question, { kind: "tastes" | "suits" | "search" }>;

/** What a library answered, or why there is no answer. */
export type Exchange = Answer | "offline" | "busy" | "silent";

/** What became of a question. */
export type AskResult =
  /** Sent; the answer will be edited in. */
  | "sent"
  /** No socket is open. */
  | "offline"
  /** The selected agreement ended before the handoff. */
  | "changed"
  /** Too many questions are waiting. */
  | "busy";

/** One library's sockets and waiting questions. */
export class LibrarySocket extends DurableObject<Env> {
  /**
   * Questions of {@link exchange} by nonce. The object can't hibernate while
   * a caller waits, so memory is enough and nothing about them is stored.
   */
  readonly #exchanges = new Map<string, (answer: Answer) => void>();

  /**
   * Whether the library looks up how a book suits someone. That can take it
   * seconds, and it answers one question after the other, so there is one at
   * a time and the other questions stay quick.
   */
  #suiting = false;

  /**
   * Opens the object and sets the heartbeat's automatic answer.
   *
   * @param ctx - The object's state.
   * @param env - Bindings.
   */
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(PING, PONG));
  }

  /**
   * The routing database.
   *
   * @returns The database.
   * @throws {Error} When the binding is missing; the Worker refuses every
   *   request before it reaches an object then.
   */
  #routing(): Routing {
    if (this.env.ROUTING === undefined) throw new Error("the ROUTING database is not bound");
    return new Routing(this.env.ROUTING);
  }

  /**
   * Takes a WebSocket. Only this Worker can reach the object, and it has
   * already signed the library in.
   *
   * @param request - The upgrade, with the library id as its path.
   * @returns The upgrade.
   */
  override async fetch(request: Request): Promise<Response> {
    const id = new URL(request.url).pathname.slice(1);
    await this.ctx.storage.put(ID, id);
    const open = this.#sockets();
    // The oldest go first: a node that lost its connection without a close
    // has already opened a new one.
    for (const socket of open.slice(0, Math.max(0, open.length + 1 - MAX_SOCKETS)))
      socket.close(1008, "too many connections");
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment(orderOf(open.at(-1)) + 1);
    const notices = await this.ctx.storage.list<ToLibrary>({ prefix: NOTICE });
    for (const notice of notices.values()) server.send(JSON.stringify(notice));
    for (const key of notices.keys()) await this.ctx.storage.delete(key);
    return new Response(null, {
      status: 101,
      webSocket: client,
      headers: { "Sec-WebSocket-Protocol": PROTOCOL },
    });
  }

  /**
   * The open sockets, oldest first; the runtime promises no order itself.
   *
   * @returns The sockets.
   */
  #sockets(): WebSocket[] {
    return this.ctx
      .getWebSockets()
      .filter((socket) => socket.readyState === WebSocket.OPEN)
      .toSorted((a, b) => orderOf(a) - orderOf(b));
  }

  /**
   * Sends a message to the library's newest socket.
   *
   * @param frame - The message.
   * @returns False when no socket is open.
   */
  #send(frame: ToLibrary): boolean {
    const socket = this.#sockets().at(-1);
    socket?.send(JSON.stringify(frame));
    return socket !== undefined;
  }

  /**
   * Asks the library something for a person on Discord.
   *
   * @param asked - The question, and where its answer goes.
   * @param sendBy - The Worker's deadline for handing over the question, Unix ms.
   * @returns Whether it was sent.
   */
  async ask(asked: Asked, sendBy: number): Promise<AskResult> {
    if (needsLink(asked.question)) {
      // A handoff can wait behind another request. Don't forward the
      // question if the original agreement has already been replaced.
      const id = await this.ctx.storage.get<string>(ID);
      if (id === undefined || Date.now() >= sendBy) return "offline";
      if ((await this.#routing().linkedName(asked.user, id, asked.agreement)) === undefined)
        return "changed";
    }
    const waiting = await this.ctx.storage.list({ prefix: WAITING, limit: MAX_WAITING });
    if (waiting.size >= MAX_WAITING) return "busy";
    const nonce = encodeBase64Url(crypto.getRandomValues(new Uint8Array(16)));
    const now = Date.now();
    const until = now + ANSWER_MS;
    const { question, ...where } = asked;
    const kept: Pending =
      question.kind === "pair" ? { kind: "pair", guild: question.guild } : { kind: question.kind };
    await this.ctx.storage.put<Waiting>(WAITING + nonce, {
      ...where,
      question: kept,
      asked: now,
      until,
    });
    // Arm the timeout before sending. A slow handoff can otherwise send a
    // private question after the Worker has already reported the timeout.
    if ((await this.ctx.storage.getAlarm()) === null) await this.ctx.storage.setAlarm(until);
    if (Date.now() >= sendBy || !this.#send({ type: "ask", nonce, user: asked.user, question })) {
      await this.ctx.storage.delete(WAITING + nonce);
      await this.#rearm();
      return "offline";
    }
    return "sent";
  }

  /**
   * Asks the library something for a person on Discord and waits for what it
   * says. An answer that the link is gone ends the link here too.
   *
   * @param user - Discord id of the person asked about.
   * @param question - The question.
   * @param wait - How long the library has, in milliseconds.
   * @param agreement - Link authorized to receive the question. Required for search.
   * @returns The answer, or why there is none.
   */
  async exchange(
    user: string,
    question: Exchanged,
    wait = ANSWER_MS,
    agreement?: string,
  ): Promise<Exchange> {
    if (question.kind === "search" && !agreement) return "offline";
    const slow = question.kind === "suits";
    if (this.#exchanges.size >= MAX_WAITING || (slow && this.#suiting)) return "busy";
    if (slow) this.#suiting = true;
    const nonce = encodeBase64Url(crypto.getRandomValues(new Uint8Array(16)));
    const asked = Date.now();
    const until = asked + wait;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const late = new Promise<null>((done) => {
      timer = setTimeout(() => done(null), wait);
    });
    const answered = new Promise<Answer>((done) => this.#exchanges.set(nonce, done));
    const destination = async () => {
      const id = await this.ctx.storage.get<string>(ID);
      if (id === undefined || Date.now() >= until) return undefined;
      if (
        agreement !== undefined &&
        (await this.#routing().linkedName(user, id, agreement)) === undefined
      )
        return undefined;
      return id;
    };
    try {
      // A stalled route must release the slot. Keep the send outside the
      // race so a late permission check cannot forward a private question.
      const id = await Promise.race([destination(), late]);
      if (id === null || Date.now() >= until) return "silent";
      if (id === undefined || !this.#send({ type: "ask", nonce, user, question })) return "offline";
      const answer = await Promise.race([answered, late]);
      if (answer === null || Date.now() >= until) return "silent";
      if (answer.kind === "refused" && answer.reason === "not_linked")
        await Promise.race([this.#routing().dropLink(user, id, asked, agreement), late]);
      return answer;
    } finally {
      clearTimeout(timer);
      this.#exchanges.delete(nonce);
      if (slow) this.#suiting = false;
    }
  }

  /**
   * Tells the library that something ended on Discord's side, now or when
   * it next connects.
   *
   * @param id - The library id.
   * @param notice - What ended.
   */
  async tell(
    id: string,
    notice: Extract<ToLibrary, { type: "unlinked" | "unpaired" }>,
  ): Promise<void> {
    if (this.#send(notice)) return;
    const kept = await this.ctx.storage.list({ prefix: NOTICE, limit: MAX_NOTICES });
    // Past the limit the library learns it from its next refused request.
    if (kept.size >= MAX_NOTICES) return;
    await this.ctx.storage.put(ID, id);
    const about = notice.type === "unlinked" ? notice.user : notice.guild;
    await this.ctx.storage.put(`${NOTICE}${notice.type}:${about}`, notice);
  }

  /**
   * Whether the library has a socket open.
   *
   * @returns True when it has.
   */
  connected(): boolean {
    return this.#sockets().length > 0;
  }

  /** Closes every socket and deletes what the object holds. */
  async remove(): Promise<void> {
    for (const socket of this.ctx.getWebSockets()) socket.close(1008, "library removed");
    const waiting = await this.ctx.storage.list<Waiting>({ prefix: WAITING });
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    // No alarm will settle these private notes now.
    for (const { application, token } of waiting.values())
      this.ctx.waitUntil(editAnswer(application, token, message(TEXT.offline)));
  }

  /**
   * A message from the library.
   *
   * @param socket - The socket it came on.
   * @param data - The message.
   */
  override async webSocketMessage(socket: WebSocket, data: string | ArrayBuffer): Promise<void> {
    const id = await this.ctx.storage.get<string>(ID);
    if (id === undefined) {
      socket.close(1008, "library removed");
      return;
    }
    if (!(await allowed(this.env.LIMIT_FRAMES, id))) {
      socket.close(1008, "too many messages");
      return;
    }
    const frame = typeof data === "string" ? parseFrame(data) : undefined;
    if (frame === undefined) {
      reply(socket, { type: "unreadable" });
      return;
    }
    switch (frame.type) {
      case "hello":
        await this.#routing().rename(id, frame.name);
        return;
      case "answer": {
        const exchange = this.#exchanges.get(frame.nonce);
        if (exchange !== undefined) {
          exchange(frame.answer);
          return;
        }
        const key = WAITING + frame.nonce;
        const waiting = await this.ctx.storage.get<Waiting>(key);
        // Deleting decides who settles it, this answer or the alarm.
        if (waiting === undefined || !(await this.ctx.storage.delete(key))) {
          reply(socket, { type: "late", nonce: frame.nonce });
          return;
        }
        try {
          // The alarm may be behind, and the deadline holds without it.
          if (waiting.until <= Date.now()) {
            reply(socket, { type: "late", nonce: frame.nonce });
            await editAnswer(
              waiting.application,
              waiting.token,
              message(waiting.shared ? TEXT.sharedUnavailable : TEXT.silent),
            );
          } else await this.#settle(id, waiting, frame.answer);
        } finally {
          await this.#rearm();
        }
        return;
      }
      case "code":
        settleRequest(
          socket,
          frame.id,
          (await this.#routing().addCode(id, frame.kind, frame.hash)) ? undefined : "code",
        );
        return;
      case "unlink":
        await this.#routing().unlink(frame.user, id);
        settleRequest(socket, frame.id, undefined);
        return;
      case "unpair":
        settleRequest(
          socket,
          frame.id,
          (await this.#routing().unpair(frame.guild, id)) ? undefined : "not_paired",
        );
        return;
      case "added":
        settleRequest(socket, frame.id, await this.#post(id, frame));
        return;
    }
  }

  /**
   * Carries out a library's answer and shows it to the person who asked.
   *
   * @param id - The library id.
   * @param waiting - The question.
   * @param answer - The library's answer.
   */
  async #settle(id: string, waiting: Waiting, answer: Answer): Promise<void> {
    // The answer has claimed the token from the alarm. A failed or stalled
    // routing check must still replace the note, without showing any books.
    const linked = needsLink(waiting.question);
    const check = this.#answerMessage(id, waiting, answer);
    const remaining = Math.max(1, waiting.until - Date.now());
    const shown = await (linked ? inTime(check, Math.min(remaining, CHECK_MS)) : check).catch(() =>
      waiting.shared ? message(TEXT.sharedUnavailable) : refusedMessage("failed"),
    );
    const late = linked && waiting.until <= Date.now();
    await editAnswer(
      waiting.application,
      waiting.token,
      late ? message(waiting.shared ? TEXT.sharedUnavailable : TEXT.silent) : shown,
    );
  }

  /**
   * What to show for an answer, after any link or pairing it settles. An
   * answer that does not fit its question counts as a failure.
   *
   * @param id - The library id.
   * @param waiting - The question.
   * @param answer - The library's answer.
   * @returns The message.
   */
  async #answerMessage(id: string, waiting: Waiting, answer: Answer): Promise<Message> {
    const { question, user } = waiting;
    // The patron authorized the write before dispatch. A later unlink
    // doesn't undo it. Confirm only that save, with no account or book data.
    if (question.kind === "wish" && answer.kind === "done") return message(TEXT.wishSaved);
    const routing = this.#routing();
    const linked = needsLink(question);
    const name = linked
      ? await routing.linkedName(user, id, waiting.agreement)
      : await routing.libraryName(id);
    if (name === undefined)
      return linked
        ? message(waiting.shared ? TEXT.sharedUnavailable : TEXT.linkChanged)
        : refusedMessage("failed");
    if (answer.kind === "refused") {
      // The library's list is the authority: it no longer knows this person.
      if (answer.reason === "not_linked")
        await routing.dropLink(user, id, waiting.asked, waiting.agreement);
      if (question.kind === "wish" && answer.reason === "expired") return message(TEXT.wishExpired);
      return waiting.shared ? message(TEXT.sharedUnavailable) : refusedMessage(answer.reason);
    }
    switch (question.kind) {
      case "wish":
        return refusedMessage("failed");
      case "search":
      case "recommend":
      case "detail":
        if (waiting.shared && question.kind !== "detail")
          return answer.kind === "books"
            ? sharedLibraryBooks(question.kind, answer, waiting.cards !== false)
            : message(TEXT.sharedUnavailable);
        if (
          question.kind === "detail" &&
          waiting.pricing &&
          answer.kind === "books" &&
          answer.books[0]
        ) {
          const book = answer.books[0];
          const suits = localAccess(book);
          return pricingMessage(
            book.title,
            undefined,
            suits ? { library: name, suits } : { library: name },
          );
        }
        return answer.kind === "books"
          ? booksMessage(question.kind, name, answer, waiting.cards !== false)
          : refusedMessage("failed");
      case "link": {
        if (answer.kind !== "done" || waiting.request === undefined)
          return refusedMessage("failed");
        const outcome = await routing.link(user, id, waiting.request);
        if (outcome === "done") return linkedMessage("patron", name);
        if (outcome === "replaced") return message(TEXT.replaced);
        // They ended it while the library decided: it must not think it holds.
        await this.tell(id, { type: "unlinked", user });
        return message(TEXT.cancelled);
      }
      case "pair": {
        if (answer.kind !== "done" || waiting.request === undefined)
          return refusedMessage("failed");
        const { guild } = question;
        const outcome = await routing.pair(guild, id, waiting.request);
        if (outcome === "done") return linkedMessage("server", name);
        if (outcome === "replaced") return message(TEXT.replaced);
        const current = (await routing.pairing(guild))?.library;
        // Another library got there first, or the server was unpaired while
        // this one decided: it must not think it won.
        await this.tell(id, { type: "unpaired", guild });
        return message(current === undefined ? TEXT.cancelled : TEXT.alreadyPaired);
      }
    }
  }

  /**
   * Posts recently added books in a paired server.
   *
   * @param id - The library id.
   * @param frame - The request.
   * @returns Why it was not posted, or undefined when it was.
   */
  async #post(
    id: string,
    frame: Extract<FromLibrary, { type: "added" }>,
  ): Promise<RequestRefusal | undefined> {
    const token = this.env.DISCORD_BOT_TOKEN;
    if (token === undefined || token === "") return "later";
    // A library that missed our answer sends the post again, perhaps long
    // after Discord forgot the nonce that would have stopped a repeat.
    const posted = async (): Promise<readonly string[]> =>
      (await this.ctx.storage.get<readonly string[]>(POSTED)) ?? [];
    // A hash, so nothing here names a server after it was unpaired.
    const nonce = (await sha256(`${id}.${frame.guild}.${frame.id}`)).slice(0, 25);
    if ((await posted()).includes(nonce)) return undefined;
    if (!(await allowed(this.env.LIMIT_POSTS, id))) return "later";
    const routing = this.#routing();
    const pairing = await routing.pairing(frame.guild);
    if (pairing?.library !== id) return "not_paired";
    // Discord counts refused calls against the whole bot, so one library's
    // broken channel is not tried again at once.
    if (pairing.blockedUntil > Date.now()) return "forbidden";
    const outcome = await postMessage(
      token,
      pairing.channel,
      addedMessage(pairing.name, frame),
      nonce,
    );
    switch (outcome) {
      case "ok":
        // Read again: other posts of the round may have ended meanwhile.
        await this.ctx.storage.put(POSTED, [...(await posted()), nonce].slice(-MAX_POSTED));
        return undefined;
      case "gone":
        await routing.dropPairing(frame.guild, id, pairing.channel);
        return "not_paired";
      case "forbidden":
      case "missing":
      case "failed":
        await routing.block(frame.guild, pairing.channel);
        return "forbidden";
      case "later":
        return "later";
    }
  }

  /** Sets the alarm for the next question that runs out, or clears it. */
  async #rearm(): Promise<void> {
    const waiting = await this.ctx.storage.list<Waiting>({ prefix: WAITING });
    if (waiting.size === 0) {
      await this.ctx.storage.deleteAlarm();
      return;
    }
    await this.ctx.storage.setAlarm(Math.min(...[...waiting.values()].map((one) => one.until)));
  }

  /** The alarm: gives up on questions the library did not answer. */
  override async alarm(): Promise<void> {
    const waiting = await this.ctx.storage.list<Waiting>({ prefix: WAITING });
    for (const [key, one] of waiting) {
      if (one.until > Date.now() || !(await this.ctx.storage.delete(key))) continue;
      await editAnswer(
        one.application,
        one.token,
        message(one.shared ? TEXT.sharedUnavailable : TEXT.silent),
      );
    }
    await this.#rearm();
  }
}

/**
 * A socket's place in the order they were opened, kept as its attachment.
 *
 * @param socket - The socket, or undefined before the first.
 * @returns Its place, 0 for none.
 */
function orderOf(socket: WebSocket | undefined): number {
  const order: unknown = socket?.deserializeAttachment();
  return typeof order === "number" ? order : 0;
}

/**
 * Sends a message on the socket a library wrote on.
 *
 * @param socket - The socket.
 * @param frame - The message.
 */
function reply(socket: WebSocket, frame: ToLibrary): void {
  // It may have closed while the request was handled.
  if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(frame));
}

/**
 * Tells a library how its request ended.
 *
 * @param socket - The socket it came on.
 * @param id - The request's id.
 * @param refusal - Why it was refused, or undefined when it was done.
 */
function settleRequest(socket: WebSocket, id: string, refusal: RequestRefusal | undefined): void {
  reply(
    socket,
    refusal === undefined ? { type: "done", id } : { type: "refused", id, reason: refusal },
  );
}
