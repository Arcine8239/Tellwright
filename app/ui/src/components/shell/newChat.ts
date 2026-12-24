// The command bar's "New agent chat" reaches the chat page: at once when it is up, else as it mounts.
let start: (() => void) | null = null;
let waiting = false;

/** The chat page hands in what its own New chat button does; returns the cleanup. */
export const registerNewChat = (open: () => void) => {
  start = open;
  if (waiting) {
    waiting = false;
    open();
  }
  return () => {
    if (start === open) start = null;
  };
};

export const askNewChat = () => {
  if (start) start();
  else waiting = true;
};
