// What an open post says of its state, and what may be done about it.

export function PostStateBar({
  closed,
  solved,
  by,
  may,
  hidden,
  onShow,
  onSet,
}: {
  closed: boolean;
  solved: boolean;
  /// Who closed it, by name.
  by: string;
  /// The author, or a moderator.
  may: boolean;
  /// Replies folded away since it was closed.
  hidden: number;
  onShow: () => void;
  onSet: (closed: boolean, solved: boolean) => void;
}) {
  if (!closed && !solved && !may) return null;
  return (
    <div className="post-state">
      {closed && <span role="status">Closed by <bdi>{by}</bdi>.</span>}
      {solved && <span role="status">Solved.</span>}
      {hidden > 0 && (
        <button type="button" onClick={onShow}>
          {hidden === 1 ? "1 later reply hidden" : `${hidden} later replies hidden`}
        </button>
      )}
      {may && (
        <>
          <button type="button" onClick={() => onSet(!closed, solved)}>
            {closed ? "Reopen" : "Close post"}
          </button>
          <button type="button" onClick={() => onSet(closed, !solved)}>
            {solved ? "Mark not solved" : "Mark solved"}
          </button>
        </>
      )}
    </div>
  );
}
