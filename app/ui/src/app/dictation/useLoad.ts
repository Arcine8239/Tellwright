import { useCallback, useEffect, useState } from "react";

type Result<T> = { status: "ok"; data: T } | { status: "error"; error: string };

/** A settings command's data, or throws its error (commands answer with a Result). */
export async function unwrap<T>(call: Promise<Result<T>>): Promise<T> {
  const r = await call;
  if (r.status === "error") throw new Error(r.error);
  return r.data;
}

export const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

export type Load<T> =
  | { state: "loading" }
  | { state: "error"; error: string }
  | { state: "ready"; data: T };

/** Runs `fetch` when `key` changes; `reload` runs it again; `set` replaces the data after a save. */
export function useLoad<T>(fetch: () => Promise<Result<T>>, key: unknown) {
  const [load, setLoad] = useState<Load<T>>({ state: "loading" });
  const [nonce, setNonce] = useState(0);

  useEffect(() => {
    let live = true;
    setLoad({ state: "loading" });
    unwrap(fetch()).then(
      (data) => live && setLoad({ state: "ready", data }),
      (err) => live && setLoad({ state: "error", error: errorText(err) }),
    );
    return () => {
      live = false;
    };
    // `fetch` is a fresh closure each render; `key` says when it asks for something new.
  }, [key, nonce]);

  const reload = useCallback(() => setNonce((n) => n + 1), []);
  const set = useCallback((data: T) => setLoad({ state: "ready", data }), []);
  return { load, reload, set };
}

/** What useLoad hands to a child page. */
export type LoadHandle<T> = { load: Load<T>; reload: () => void; set: (data: T) => void };
