// Small inline icon set (no icon font / network fetch).
const p = { width: 16, height: 16, viewBox: "0 0 16 16", fill: "none", stroke: "currentColor", strokeWidth: 1.4, strokeLinecap: "round", strokeLinejoin: "round" } as const;

export const IconFolder = ({ open }: { open?: boolean }) => (
  <svg {...p} className="ic ic-folder">
    {open ? <path d="M1.5 4.5v8h11l2-5.5H4l-1.5 4M1.5 4.5V3h4l1.5 1.5h5V7" /> : <path d="M1.5 3h4.5l1.5 1.5h7v8.5h-13z" />}
  </svg>
);
export const IconServer = () => (
  <svg {...p} className="ic ic-session">
    <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
    <path d="M4 6l2 2-2 2M7.5 10.5h4" />
  </svg>
);
export const IconChevron = ({ open }: { open: boolean }) => (
  <svg {...p} width={12} height={12} className="ic-chevron" style={{ transform: open ? "rotate(90deg)" : undefined }}>
    <path d="M6 4l4 4-4 4" />
  </svg>
);
export const IconPlus = () => (<svg {...p}><path d="M8 3v10M3 8h10" /></svg>);
export const IconFolderPlus = () => (<svg {...p}><path d="M1.5 3h4.5l1.5 1.5h7v8.5h-13zM8 7v4M6 9h4" /></svg>);
export const IconPlay = () => (<svg {...p}><path d="M4.5 3l8 5-8 5z" /></svg>);
export const IconStop = () => (<svg {...p}><rect x="3.5" y="3.5" width="9" height="9" rx="1" /></svg>);
export const IconRefresh = () => (<svg {...p}><path d="M13 8a5 5 0 1 1-1.5-3.6M13 2.5v3h-3" /></svg>);
export const IconRecord = ({ on }: { on: boolean }) => (
  <svg {...p}><circle cx="8" cy="8" r="5" fill={on ? "#d33" : "none"} stroke={on ? "#d33" : "currentColor"} /></svg>
);
export const IconSearch = () => (<svg {...p}><circle cx="7" cy="7" r="4.5" /><path d="M10.5 10.5L14 14" /></svg>);
export const IconSidebar = () => (<svg {...p}><rect x="1.5" y="2.5" width="13" height="11" rx="1.5" /><path d="M6 2.5v11" /></svg>);
export const IconTheme = () => (<svg {...p}><circle cx="8" cy="8" r="5.5" /><path d="M8 2.5v11a5.5 5.5 0 0 0 0-11z" fill="currentColor" /></svg>);
export const IconEdit = () => (<svg {...p}><path d="M10.5 2.5l3 3-8 8H2.5v-3z" /></svg>);
