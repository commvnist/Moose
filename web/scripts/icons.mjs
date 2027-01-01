// Writes src/icons/index.tsx from Lucide's SVG files: one React component
// per icon the app uses, drawn exactly as Lucide draws it. To add an icon,
// add it to `names` and run, from web/:
//
//   mkdir -p /tmp/lucide && npm pack lucide-static@1.91.0 --pack-destination /tmp/lucide
//   tar -xzf /tmp/lucide/lucide-static-1.91.0.tgz -C /tmp/lucide
//   node scripts/icons.mjs /tmp/lucide/package src/icons/index.tsx
//
// and copy the package's LICENSE to src/icons/LICENSE if its version changed.
import { readFileSync, writeFileSync } from "node:fs";
const [dir, out] = process.argv.slice(2);
const names = {
  Settings: "settings", Trash: "trash-2", FolderPlus: "folder-plus", Speaker: "volume-2",
 Hash: "hash", Plus: "plus", Close: "x", Home: "house", Mic: "mic", MicOff: "mic-off",
  Headphones: "headphones", HeadphonesOff: "headphone-off", Video: "video", VideoOff: "video-off", Phone: "phone",
  PhoneOff: "phone-off", Paperclip: "paperclip", Send: "send-horizontal", Lock: "lock", Users: "users",
  Download: "download", File: "file", Copy: "copy", ChevronLeft: "chevron-left", ChevronRight: "chevron-right", Search: "search",
  ScreenShare: "screen-share", ScreenShareOff: "screen-share-off", Maximize: "maximize", Flag: "flag",
  ShieldCheck: "shield-check", ScanQrCode: "scan-qr-code",
  Pin: "pin", PinOff: "pin-off", Thread: "messages-square", Forum: "message-square-text",
  Ban: "ban", Bell: "bell", BellOff: "bell-off",
  Reply: "reply", SmilePlus: "smile-plus", Smile: "smile", Pencil: "pencil",
  PhoneMissed: "phone-missed", Minimize: "minimize", ChevronUp: "chevron-up", ChevronDown: "chevron-down",
  Clock: "clock", Play: "play", Ellipsis: "ellipsis", ArrowDown: "arrow-down",
  ChartColumn: "chart-column",
};
let src = `// Icons from Lucide ${JSON.parse(readFileSync(dir + "/package.json", "utf8")).version} (https://lucide.dev),
// copied as drawn. Lucide is under the ISC License; the icons it took from
// Feather are under the MIT License. Both notices are in
// web/src/icons/LICENSE.
//
// Written by web/scripts/icons.mjs: change that and run it, rather than edit.

import type { SVGProps } from "react";

type IconProps = Omit<SVGProps<SVGSVGElement>, "children"> & { size?: number };

/// A 24-unit line icon: 16 in rows, 20 in bars, at the standard text size,
/// and growing with it. It is drawn in the text colour. It is
/// decoration (hidden from assistive technology): name what it stands for
/// on the control that holds it.
function Svg({ size = 16, className, children, ...rest }: IconProps & { children: React.ReactNode }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      width={\`\${size / 16}rem\`}
      height={\`\${size / 16}rem\`}
      fill="none"
      stroke="currentColor"
      strokeWidth={size > 16 ? 1.75 : 2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      className={className ? \`icon \${className}\` : "icon"}
      {...rest}
    >
      {children}
    </svg>
  );
}
`;
for (const [name, file] of Object.entries(names)) {
  const svg = readFileSync(`${dir}/icons/${file}.svg`, "utf8").replace(/\s+/g, " ");
  const body = svg.replace(/.*?<svg[^>]*>/, "").replace(/<\/svg>.*/, "").trim();
  if (!/^(<(path|line|circle|rect|polyline|polygon|ellipse)( [a-z0-9-]+="[^"]*")+ ?\/> ?)+$/.test(body)) {
    throw new Error(`unexpected markup in ${file}: ${body}`);
  }
  for (const [, attr] of body.matchAll(/ ([a-zA-Z-]+)=/g)) {
    if (!["d", "x", "y", "x1", "x2", "y1", "y2", "cx", "cy", "r", "rx", "ry", "width", "height", "points", "fill"].includes(attr)) {
      throw new Error(`attribute ${attr} needs a JSX name in ${file}`);
    }
  }
  src += `\nexport function ${name}Icon(props: IconProps) {\n  return (\n    <Svg {...props}>\n      ${body.replace(/ ?\/> ?/g, " />\n      ").trim()}\n    </Svg>\n  );\n}\n`;
}
writeFileSync(out, src);
