import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkBreaks from "remark-breaks";
import rehypeHighlight from "rehype-highlight";

const stripToolTags = (s: string) => s.replace(/<tool_call>[\s\S]*?(<\/tool_call>|$)/g, "").trim();

// Small models often wrap a whole answer in ```markdown … ``` — render it instead of showing a code block.
const unwrapFence = (s: string) => {
  const m = s.match(/^```(?:markdown|md)\s*\n([\s\S]*?)(?:\n```\s*)?$/i);
  return m ? m[1] : s;
};

// While streaming, close an unterminated code fence so the partial block renders as code, not prose.
const closeFence = (s: string) => ((s.match(/^\s*```/gm)?.length ?? 0) % 2 ? s + "\n```" : s);

export const Markdown = memo(function Markdown({ text, live }: { text: string; live?: boolean }) {
  let clean = unwrapFence(stripToolTags(text));
  if (live) clean = closeFence(clean);
  if (!clean) return null;
  return (
    <div className={`md${live ? " caret" : ""}`}>
      <ReactMarkdown
        remarkPlugins={[remarkGfm, remarkBreaks]}
        rehypePlugins={[[rehypeHighlight, { detect: false, ignoreMissing: true }]]}
        components={{ a: ({ node, ...p }) => <a {...p} target="_blank" rel="noreferrer" /> }}
      >
        {clean}
      </ReactMarkdown>
    </div>
  );
});
