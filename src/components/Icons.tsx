import type { ReactNode, SVGProps } from "react";

export type IconName =
  | "activity"
  | "alert"
  | "antigravity"
  | "arrow-down-left"
  | "arrow-up-right"
  | "check"
  | "chevron-right"
  | "claude"
  | "codex"
  | "clock"
  | "copilot"
  | "copy"
  | "database"
  | "deepseek"
  | "download"
  | "external"
  | "gemini"
  | "github"
  | "google"
  | "grid"
  | "info"
  | "key"
  | "llamacpp"
  | "magnitude"
  | "mistral"
  | "moltra"
  | "monitor"
  | "ollama"
  | "opencode"
  | "openrouter"
  | "power"
  | "radiance"
  | "refresh"
  | "settings"
  | "shield"
  | "sparkles"
  | "strata"
  | "terminal"
  | "trash"
  | "vllm"
  | "wallet"
  | "x"
  | "zap";

const paths: Record<IconName, ReactNode> = {
  activity: <path d="M3 12h4l2.5-7 5 14 2.5-7H21" />,
  alert: (
    <>
      <path d="M12 9v4" />
      <path d="M12 17h.01" />
      <path d="M10.3 3.9 2.6 17a2 2 0 0 0 1.7 3h15.4a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0Z" />
    </>
  ),
  "arrow-down-left": (
    <>
      <path d="M17 7 7 17" />
      <path d="M17 17H7V7" />
    </>
  ),
  "arrow-up-right": (
    <>
      <path d="M7 17 17 7" />
      <path d="M8 7h9v9" />
    </>
  ),
  check: <path d="m5 12 4 4L19 6" />,
  "chevron-right": <path d="m9 18 6-6-6-6" />,
  // Official Antigravity logo from Google's published asset: the full blurred
  // aurora mark masked into the hill silhouette. Geometry is verbatim from the
  // source SVG's 180x180 viewBox, scaled into the 24x24 icon grid; def ids are
  // prefixed `tf-antigravity-` to avoid collisions with other inline SVGs.
  antigravity: (
    <g stroke="none" transform="translate(-2.4 -2.4) scale(0.16)">
      <path
        d="M144.248 149.062C151.748 154.688 162.998 150.938 152.685 140.625C121.748 110.625 128.31 28.125 89.8727 28.125C51.4352 28.125 57.9977 110.625 27.0602 140.625C15.8102 151.875 27.9977 154.688 35.4977 149.062C64.5602 129.375 62.6852 94.6875 89.8727 94.6875C117.06 94.6875 115.185 129.375 144.248 149.062Z"
        fill="#3186FF"
      />
      <mask
        id="tf-antigravity-mask"
        style={{ maskType: "alpha" }}
        maskUnits="userSpaceOnUse"
        x="22"
        y="28"
        width="136"
        height="125"
      >
        <path
          d="M144.248 149.062C151.748 154.688 162.998 150.938 152.685 140.625C121.748 110.625 128.31 28.125 89.8727 28.125C51.4352 28.125 57.9977 110.625 27.0602 140.625C15.8102 151.875 27.9977 154.688 35.4977 149.062C64.5602 129.375 62.6852 94.6875 89.8727 94.6875C117.06 94.6875 115.185 129.375 144.248 149.062Z"
          fill="white"
        />
      </mask>
      <g mask="url(#tf-antigravity-mask)">
        <g filter="url(#tf-antigravity-f0)">
          <ellipse
            cx="36.6225"
            cy="43.0872"
            rx="36.6225"
            ry="43.0872"
            transform="matrix(-0.112784 0.99362 -0.99362 -0.112781 106.557 -26.4847)"
            fill="#FFE432"
          />
        </g>
        <g filter="url(#tf-antigravity-f1)">
          <ellipse
            cx="155.163"
            cy="54.9292"
            rx="47.4118"
            ry="48.4541"
            transform="rotate(76.9243 155.163 54.9292)"
            fill="#FC413D"
          />
        </g>
        <g filter="url(#tf-antigravity-f2)">
          <ellipse
            cx="14.6006"
            cy="65.4425"
            rx="49.5515"
            ry="64.192"
            transform="rotate(74.1257 14.6006 65.4425)"
            fill="#00B95C"
          />
        </g>
        <g filter="url(#tf-antigravity-f3)">
          <ellipse
            cx="14.6006"
            cy="65.4425"
            rx="49.5515"
            ry="64.192"
            transform="rotate(74.1257 14.6006 65.4425)"
            fill="#00B95C"
          />
        </g>
        <g filter="url(#tf-antigravity-f4)">
          <ellipse
            cx="18.1226"
            cy="67.414"
            rx="48.5679"
            ry="53.4688"
            transform="rotate(45.6065 18.1226 67.414)"
            fill="#00B95C"
          />
        </g>
        <g filter="url(#tf-antigravity-f5)">
          <ellipse
            cx="121.837"
            cy="166.945"
            rx="46.6356"
            ry="44.9084"
            transform="rotate(76.9243 121.837 166.945)"
            fill="#3186FF"
          />
        </g>
        <g filter="url(#tf-antigravity-f6)">
          <ellipse
            cx="53.9456"
            cy="56.8997"
            rx="53.9456"
            ry="56.8997"
            transform="matrix(-0.409539 0.912293 -0.912294 -0.409537 162.811 -25.895)"
            fill="#FBBC04"
          />
        </g>
        <g filter="url(#tf-antigravity-f7)">
          <path
            d="M4.21557 239.063C-25.3231 227.467 25.1577 132.061 37.7105 100.085C50.2634 68.1097 84.3853 51.5888 113.924 63.1848C143.463 74.7809 178.474 138.65 165.921 170.626C153.368 202.601 33.7543 250.659 4.21557 239.063Z"
            fill="#3186FF"
          />
        </g>
        <g filter="url(#tf-antigravity-f8)">
          <path
            d="M183.197 120.315C175.289 129.545 154.652 124.839 137.102 109.803C119.553 94.7668 111.738 75.0955 119.646 65.8656C127.554 56.6357 148.191 61.3423 165.74 76.3782C183.289 91.414 191.105 111.085 183.197 120.315Z"
            fill="#749BFF"
          />
        </g>
        <g filter="url(#tf-antigravity-f9)">
          <ellipse
            cx="148.928"
            cy="36.7252"
            rx="71.1018"
            ry="44.199"
            transform="rotate(34.0763 148.928 36.7252)"
            fill="#FC413D"
          />
        </g>
        <g filter="url(#tf-antigravity-f10)">
          <ellipse
            cx="37.848"
            cy="46.0346"
            rx="38.1008"
            ry="22.1575"
            transform="rotate(112.516 37.848 46.0346)"
            fill="#FFEE48"
          />
        </g>
      </g>
      <defs>
        <filter
          id="tf-antigravity-f0"
          x="4.09591"
          y="-44.1761"
          width="111.037"
          height="98.4416"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="6.25234" />
        </filter>
        <filter
          id="tf-antigravity-f1"
          x="46.2974"
          y="-53.0009"
          width="217.731"
          height="215.86"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="30.2268" />
        </filter>
        <filter
          id="tf-antigravity-f2"
          x="-100.018"
          y="-36.7558"
          width="229.238"
          height="204.397"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="25.6957" />
        </filter>
        <filter
          id="tf-antigravity-f3"
          x="-100.018"
          y="-36.7558"
          width="229.238"
          height="204.397"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="25.6957" />
        </filter>
        <filter
          id="tf-antigravity-f4"
          x="-84.3985"
          y="-35.003"
          width="205.042"
          height="204.834"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="25.6957" />
        </filter>
        <filter
          id="tf-antigravity-f5"
          x="27.9915"
          y="71.5493"
          width="187.691"
          height="190.791"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="24.4184" />
        </filter>
        <filter
          id="tf-antigravity-f6"
          x="-11.8808"
          y="-98.7085"
          width="201.38"
          height="197.45"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="22.1301" />
        </filter>
        <filter
          id="tf-antigravity-f7"
          x="-44.4432"
          y="19.9522"
          width="252.513"
          height="260.404"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="19.7631" />
        </filter>
        <filter
          id="tf-antigravity-f8"
          x="81.1915"
          y="25.7722"
          width="140.46"
          height="134.637"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="17.6843" />
        </filter>
        <filter
          id="tf-antigravity-f9"
          x="55.1499"
          y="-47.2531"
          width="187.555"
          height="167.957"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="14.9365" />
        </filter>
        <filter
          id="tf-antigravity-f10"
          x="-24.2633"
          y="-27.1515"
          width="124.223"
          height="146.372"
          filterUnits="userSpaceOnUse"
          colorInterpolationFilters="sRGB"
        >
          <feGaussianBlur stdDeviation="18.4865" />
        </filter>
      </defs>
    </g>
  ),
  // Gemini CLI app icon: rounded square with a blue->purple->red gradient
  // ring, dark interior and the gradient chevron mark, redrawn from the
  // official icon. Def ids are prefixed `tf-gemini-`.
  gemini: (
    <g stroke="none">
      <defs>
        <linearGradient id="tf-gemini-ring" x1="0" y1="1" x2="1" y2="0">
          <stop offset="0" stopColor="#1783FF" />
          <stop offset="0.5" stopColor="#9A7BEF" />
          <stop offset="1" stopColor="#F0506A" />
        </linearGradient>
        <linearGradient id="tf-gemini-chevron" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#1783FF" />
          <stop offset="0.6" stopColor="#5E8CF2" />
          <stop offset="1" stopColor="#C579E6" />
        </linearGradient>
      </defs>
      <rect
        x="1.6"
        y="1.6"
        width="20.8"
        height="20.8"
        rx="6"
        fill="#1E222B"
        stroke="url(#tf-gemini-ring)"
        strokeWidth="1.7"
      />
      <polygon
        points="7.2,5.8 16.8,11.3 16.8,14.2 7.2,18.5 7.2,15.6 13.5,12 7.2,8.4"
        fill="url(#tf-gemini-chevron)"
      />
    </g>
  ),
  // Google's official four-colour "G" mark, used on the Antigravity and
  // Gemini "Sign in with Google" buttons. Verbatim 48x48 paths scaled into
  // the 24x24 icon grid.
  google: (
    <g stroke="none" transform="scale(0.5)">
      <path
        d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"
        fill="#EA4335"
      />
      <path
        d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"
        fill="#4285F4"
      />
      <path
        d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"
        fill="#FBBC05"
      />
      <path
        d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"
        fill="#34A853"
      />
    </g>
  ),
  claude: (
    <g fill="#D97757" stroke="none">
      <path
        d="M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z"
        fillRule="nonzero"
      />
    </g>
  ),
  codex: (
    <g fill="#E7ECF4" stroke="none">
      <path d="M22.282 9.821a5.985 5.985 0 0 0-.516-4.91 6.046 6.046 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a5.985 5.985 0 0 0-3.998 2.9 6.046 6.046 0 0 0 .743 7.097 5.98 5.98 0 0 0 .51 4.911 6.051 6.051 0 0 0 6.515 2.9A5.985 5.985 0 0 0 13.26 24a6.056 6.056 0 0 0 5.772-4.206 5.99 5.99 0 0 0 3.997-2.9 6.056 6.056 0 0 0-.747-7.073zM13.26 22.43a4.476 4.476 0 0 1-2.876-1.04l.141-.081 4.779-2.758a.795.795 0 0 0 .392-.681v-6.737l2.02 1.168a.071.071 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494zM3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085 4.783 2.759a.771.771 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646zM2.34 7.896a4.485 4.485 0 0 1 2.366-1.973V11.6a.766.766 0 0 0 .388.676l5.815 3.355-2.02 1.168a.076.076 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.076.076 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667zm2.01-3.023l-.141-.085-4.774-2.782a.776.776 0 0 0-.785 0L9.409 9.23V6.897a.066.066 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.795.795 0 0 0-.393.681zm1.097-2.365l2.602-1.5 2.607 1.5v2.999l-2.597 1.5-2.607-1.5Z" />
    </g>
  ),
  clock: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3 2" />
    </>
  ),
  copilot: (
    <g fill="#8B5CF6" stroke="none">
      <path d="M23.922 16.992c-.861 1.495-5.859 5.023-11.922 5.023-6.063 0-11.061-3.528-11.922-5.023A.641.641 0 0 1 0 16.736v-2.869a.841.841 0 0 1 .053-.22c.372-.935 1.347-2.292 2.605-2.656.167-.429.414-1.055.644-1.517a10.195 10.195 0 0 1-.052-1.086c0-1.331.282-2.499 1.132-3.368.397-.406.89-.717 1.474-.952 1.399-1.136 3.392-2.093 6.122-2.093 2.731 0 4.767.957 6.166 2.093.584.235 1.077.546 1.474.952.85.869 1.132 2.037 1.132 3.368 0 .368-.014.733-.052 1.086.23.462.477 1.088.644 1.517 1.258.364 2.233 1.721 2.605 2.656a.832.832 0 0 1 .053.22v2.869a.641.641 0 0 1-.078.256ZM12.172 11h-.344a4.323 4.323 0 0 1-.355.508C10.703 12.455 9.555 13 7.965 13c-1.725 0-2.989-.359-3.782-1.259a2.005 2.005 0 0 1-.085-.104L4 11.741v6.585c1.435.779 4.514 2.179 8 2.179 3.486 0 6.565-1.4 8-2.179v-6.585l-.098-.104s-.033.045-.085.104c-.793.9-2.057 1.259-3.782 1.259-1.59 0-2.738-.545-3.508-1.492a4.323 4.323 0 0 1-.355-.508h-.016.016Zm.641-2.935c.136 1.057.403 1.913.878 2.497.442.544 1.134.938 2.344.938 1.573 0 2.292-.337 2.657-.751.384-.435.558-1.15.558-2.361 0-1.14-.243-1.847-.705-2.319-.477-.488-1.319-.862-2.824-1.025-1.487-.161-2.192.138-2.533.529-.269.307-.437.808-.438 1.578v.021c0 .265.021.562.063.893Zm-1.626 0c.042-.331.063-.628.063-.894v-.02c-.001-.77-.169-1.271-.438-1.578-.341-.391-1.046-.69-2.533-.529-1.505.163-2.347.537-2.824 1.025-.462.472-.705 1.179-.705 2.319 0 1.211.175 1.926.558 2.361.365.414 1.084.751 2.657.751 1.21 0 1.902-.394 2.344-.938.475-.584.742-1.44.878-2.497Z" />
      <path d="M14.5 14.25a1 1 0 0 1 1 1v2a1 1 0 0 1-2 0v-2a1 1 0 0 1 1-1Zm-5 0a1 1 0 0 1 1 1v2a1 1 0 0 1-2 0v-2a1 1 0 0 1 1-1Z" />
    </g>
  ),
  copy: (
    <>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M15 9V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h4" />
    </>
  ),
  database: (
    <>
      <ellipse cx="12" cy="5" rx="8" ry="3" />
      <path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5" />
      <path d="M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6" />
    </>
  ),
  deepseek: (
    <g fill="#4D6BFE" stroke="none">
      <path d="M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614zm1-6.44a.306.306 0 01.415-.287.302.302 0 01.2.288.306.306 0 01-.31.307.303.303 0 01-.304-.308zm3.11 1.596c-.2.081-.399.151-.59.16a1.245 1.245 0 01-.798-.254c-.274-.23-.47-.358-.552-.758a1.73 1.73 0 01.016-.588c.07-.327-.008-.537-.239-.727-.187-.156-.426-.199-.688-.199a.559.559 0 01-.254-.078c-.11-.054-.2-.19-.114-.358.028-.054.16-.186.192-.21.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.391.451.462.576.685.914.176.265.336.537.445.848.067.195-.019.354-.25.452z" />
    </g>
  ),
  download: (
    <>
      <path d="M12 3v12" />
      <path d="m7 10 5 5 5-5" />
      <path d="M5 21h14" />
    </>
  ),
  external: (
    <>
      <path d="M14 3h7v7" />
      <path d="M10 14 21 3" />
      <path d="M21 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5" />
    </>
  ),
  github: (
    <g fill="#E6EDF3" stroke="none">
      <path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12" />
    </g>
  ),
  grid: (
    <>
      <rect x="3" y="3" width="7" height="7" rx="1.5" />
      <rect x="14" y="3" width="7" height="7" rx="1.5" />
      <rect x="3" y="14" width="7" height="7" rx="1.5" />
      <rect x="14" y="14" width="7" height="7" rx="1.5" />
    </>
  ),
  info: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 16v-4" />
      <path d="M12 8h.01" />
    </>
  ),
  key: (
    <>
      <circle cx="8" cy="15" r="4" />
      <path d="m11 12 9-9" />
      <path d="m17 6 3 3" />
      <path d="m15 8 3 3" />
    </>
  ),
  // Official llama.cpp mark: the logo (mark) part of
  // https://github.com/ggml-org/llama-brand/blob/master/logo/svg/cover/llama-cpp/cover-llama-cpp-dark.svg
  // — the two #FAFAFA paths verbatim; the nested viewBox is the mark's bbox
  // in the source coordinate space. stroke="none" blocks the icon's
  // inherited currentColor stroke from outlining the official geometry.
  llamacpp: (
    <svg viewBox="0 40 520 520" width="24" height="24" stroke="none">
      <path
        transform="translate(0 40) scale(0.866667)"
        d="M600 392L504.249 558L504.137 557.929C487.252 584.069 458.193 600 426.864 600H120L240 392H600Z"
        fill="#FAFAFA"
      />
      <path
        transform="translate(0 40) scale(0.866667)"
        d="M240 392H0L199.602 46.0254C216.032 17.5463 246.411 3.25756e-05 279.29 0H466.154L240 392Z"
        fill="#FAFAFA"
      />
    </svg>
  ),
  // Official vLLM mark (the yellow/blue two-triangle V) from
  // https://vllm.ai/vLLM-Full-Dark-Mode-Logo.svg — wordmark omitted so the
  // mark reads at icon sizes. The nested viewBox is the mark's padded bbox in
  // the source 384x192 coordinate space. stroke="none" blocks the icon's
  // inherited currentColor stroke.
  vllm: (
    <svg viewBox="27.8 65 74 74" width="24" height="24" stroke="none">
      <path
        fill="#FDB515"
        fillRule="evenodd"
        d="m58.465023 81.84252l0 55.30709l-27.653543 -55.30709z"
      />
      <path
        fill="#30A2FF"
        fillRule="evenodd"
        d="m58.46389 137.14961l21.72966 0l18.653542 -70.38583l-25.574806 13.461945z"
      />
    </svg>
  ),
  // Official Magnitude mark extracted from assets/brand/icon-dark.svg.
  magnitude: (
    <svg viewBox="354 234 134 128" width="24" height="24" stroke="none">
      <g fill="#FFFFFF">
        <path d="m434.63 302.73c-.5-.47-1.28-.49-1.8-.03-2.94 2.61-7.29 4.14-11.89 4.14s-8.94-1.53-11.89-4.14c-.52-.46-1.29-.44-1.8.03l-2.5 2.33c-.58.55-.56 1.46.03 2 4.08 3.74 9.88 5.87 16.15 5.87s12.07-2.12 16.15-5.87c.59-.54.61-1.46.03-2z" />
        <path d="M480.86 252.62c-.26-5.79-4.82-10.55-10.61-11.06-15.89-1.4-32.48-2.1-49.31-2.1s-33.42.71-49.31 2.1c-5.79.51-10.35 5.26-10.61 11.06-.5 11.2-.75 22.65-.75 34.02s.25 22.81.75 34.02c.26 5.79 4.82 10.55 10.61 11.06 12.17 1.07 24.75 1.73 37.53 1.98v7.35c0 3.45-2.8 6.25-6.25 6.25h-1.49c-.74 0-1.35.6-1.35 1.35v5.84c0 .74.6 1.35 1.35 1.35h39.03c.74 0 1.35-.6 1.35-1.35v-5.84c0-.74-.6-1.35-1.35-1.35h-1.49c-3.45 0-6.25-2.8-6.25-6.25v-7.35c12.78-.25 25.36-.91 37.53-1.98 5.79-.51 10.35-5.26 10.61-11.06.5-11.2.75-22.65.75-34.02.01-11.37-.24-22.82-.74-34.02zm-8.52 67.67c-.07 1.53-1.26 2.78-2.78 2.91-15.66 1.38-32.01 2.07-48.61 2.07s-32.95-.7-48.61-2.07c-1.53-.13-2.72-1.38-2.78-2.91-.49-11.08-.74-22.41-.74-33.66s.25-22.57.74-33.66c.07-1.53 1.26-2.78 2.78-2.91 10.56-.93 21.44-1.54 32.49-1.85 1.94-.05 3.83.7 5.2 2.08l7.65 7.65c1.8 1.8 4.71 1.8 6.51 0l7.65-7.65c1.38-1.38 3.26-2.13 5.2-2.08 11.05.3 21.94.92 32.49 1.85 1.53.13 2.72 1.38 2.78 2.91.49 11.08.74 22.41.74 33.66.03 11.25-.22 22.58-.71 33.66z" />
        <path d="M456.21 273.69h-18.59c-1.33 0-2.24 1.35-1.73 2.58l1.63 3.98-11.97 4.91c-.51.21-.75.79-.54 1.3l1.16 2.82c.21.51.79.75 1.3.54l11.97-4.91 1.69 4.12c.51 1.24 2.11 1.56 3.06.61l13.18-13.18c1.02-1.01.29-2.77-1.16-2.77zM414.56 273.69h-18.59c-1.33 0-2.24 1.35-1.73 2.58l1.63 3.98-11.97 4.91c-.51.21-.75.79-.54 1.3l1.16 2.82c.21.51.79.75 1.3.54l11.97-4.91 1.69 4.12c.51 1.24 2.11 1.56 3.06.61l13.18-13.18c1.02-1.01.29-2.77-1.16-2.77z" />
      </g>
    </svg>
  ),
  // Moltra "M" mark, traced from the reference logo in a 100x80 design grid
  // (20.4-unit strokes, 10.2-unit caps, 57.2-degree diagonals, ~20-unit legs
  // with diagonal cut tops) and scaled into the shared 24x24 icon grid
  // (mark ~85% wide). `stroke="none"` blocks the Icon wrapper's currentColor
  // stroke; the gradients use userSpaceOnUse so the bands keep their
  // horizontal-ish shading and the legs their vertical shading.
  moltra: (
    <g stroke="none" transform="translate(1.75 3.8) scale(0.205)">
      <defs>
        <linearGradient
          id="moltra-leg-l"
          gradientUnits="userSpaceOnUse"
          x1="0"
          y1="23.5"
          x2="0"
          y2="80"
        >
          <stop offset="0%" stopColor="#C24D2D" />
          <stop offset="30%" stopColor="#C95633" />
          <stop offset="46.5%" stopColor="#D46238" />
          <stop offset="64%" stopColor="#D9703D" />
          <stop offset="82%" stopColor="#E07F3D" />
          <stop offset="100%" stopColor="#E38840" />
        </linearGradient>
        <linearGradient
          id="moltra-back"
          gradientUnits="userSpaceOnUse"
          x1="0.46"
          y1="-0.04"
          x2="53.16"
          y2="-5.02"
        >
          <stop offset="0%" stopColor="#B63F29" />
          <stop offset="25%" stopColor="#C24D2E" />
          <stop offset="50%" stopColor="#CE5B33" />
          <stop offset="75%" stopColor="#DA6837" />
          <stop offset="100%" stopColor="#E6763C" />
        </linearGradient>
        <linearGradient
          id="moltra-front"
          gradientUnits="userSpaceOnUse"
          x1="29.29"
          y1="-4.14"
          x2="95.29"
          y2="-13.47"
        >
          <stop offset="0%" stopColor="#D66335" />
          <stop offset="25%" stopColor="#DC763A" />
          <stop offset="50%" stopColor="#E28840" />
          <stop offset="75%" stopColor="#E89B45" />
          <stop offset="100%" stopColor="#EEAD4B" />
        </linearGradient>
        <linearGradient
          id="moltra-leg-r"
          gradientUnits="userSpaceOnUse"
          x1="0"
          y1="23.5"
          x2="0"
          y2="80"
        >
          <stop offset="0%" stopColor="#E89B46" />
          <stop offset="20%" stopColor="#E69646" />
          <stop offset="35%" stopColor="#E18742" />
          <stop offset="50%" stopColor="#DA703B" />
          <stop offset="65%" stopColor="#D15E37" />
          <stop offset="80%" stopColor="#BD4B2D" />
          <stop offset="100%" stopColor="#B04227" />
        </linearGradient>
      </defs>
      <path
        d="M0 23.5 L20 54.75 L20 70 A10 10 0 0 1 0 70 Z"
        fill="url(#moltra-leg-l)"
      />
      <line
        x1="11.64"
        y1="10.17"
        x2="50"
        y2="69.67"
        stroke="url(#moltra-back)"
        strokeWidth="20.4"
        strokeLinecap="round"
      />
      <path
        d="M80 54.75 L100 23.5 L100 70 A10 10 0 0 1 80 70 Z"
        fill="url(#moltra-leg-r)"
      />
      <line
        x1="50"
        y1="69.67"
        x2="88.36"
        y2="10.17"
        stroke="url(#moltra-front)"
        strokeWidth="20.4"
        strokeLinecap="round"
      />
    </g>
  ),
  // Official Mistral geometric M mark: exact 7x5 grid extracted from the
  // official SVG (viewBox 0 0 98 22), scaled 3px/unit and centered in 24x24.
  // The wide mark letterboxes in a square box, so the artwork is scaled up
  // ~12% around the center to visually match the other providers' logos.
  mistral: (
    <g
      stroke="none"
      transform="translate(12 12) scale(1.12) translate(-12 -12)"
    >
      <rect x="4.5" y="4.5" width="3" height="3" fill="#FFAF01" />
      <rect x="16.5" y="4.5" width="3" height="3" fill="#FFAF01" />
      <rect x="4.5" y="7.5" width="6" height="3" fill="#FF8204" />
      <rect x="13.5" y="7.5" width="6" height="3" fill="#FF8204" />
      <rect x="4.5" y="10.5" width="15" height="3" fill="#FA500F" />
      <rect x="4.5" y="13.5" width="3" height="3" fill="#E51300" />
      <rect x="10.5" y="13.5" width="3" height="3" fill="#E51300" />
      <rect x="16.5" y="13.5" width="3" height="3" fill="#E51300" />
      <rect x="1.5" y="16.5" width="9" height="3" fill="#C4001D" />
      <rect x="13.5" y="16.5" width="9" height="3" fill="#C4001D" />
    </g>
  ),
  monitor: (
    <>
      <rect x="3" y="4" width="18" height="13" rx="2" />
      <path d="M8 21h8" />
      <path d="M12 17v4" />
    </>
  ),
  ollama: (
    <g fill="#FFFFFF" fillRule="evenodd" stroke="none">
      <path d="M7.6.8c-.9 0-1.7.9-2 2.4-.2 1.1-.2 2.4-.1 3.7-1.1.8-1.8 2-2 3.4-.2 1.1 0 2.3.5 3.2-.6 1.1-.9 2.4-.8 3.7.1 1 .4 2 .9 2.8-.4 1.1-.5 2.2-.3 3.3.1.4.4.7.8.7h14.8c.4 0 .7-.3.8-.7.2-1.1.1-2.2-.3-3.3.5-.8.8-1.8.9-2.8.1-1.3-.2-2.6-.8-3.7.5-.9.7-2.1.5-3.2-.2-1.4-.9-2.6-2-3.4.1-1.3.1-2.6-.1-3.7-.3-1.5-1.1-2.4-2-2.4-.9 0-1.7.8-2.2 2.1-.2.5-.3 1.1-.4 1.6-.6-.3-1.3-.4-2-.4s-1.4.1-2 .4c-.1-.5-.2-1.1-.4-1.6C9.3 1.6 8.5.8 7.6.8Zm.1 2c.3 0 .7.6.9 1.6.1.4.1.9.1 1.3-.6.1-1.2.3-1.7.6 0-.9 0-1.8.2-2.5.1-.6.3-1 .5-1Zm8.6 0c.2 0 .4.4.5 1 .2.7.2 1.6.2 2.5-.5-.3-1.1-.5-1.7-.6 0-.4 0-.9.1-1.3.2-1 .6-1.6.9-1.6Zm-8.6 7.4a1.1 1.1 0 1 1 0 2.2 1.1 1.1 0 0 1 0-2.2Zm8.6 0a1.1 1.1 0 1 1 0 2.2 1.1 1.1 0 0 1 0-2.2Zm-4.3.7c1.9 0 3.4 1.1 3.4 2.5 0 1.4-1.5 2.4-3.4 2.4s-3.4-1-3.4-2.4c0-1.4 1.5-2.5 3.4-2.5Zm0 1c-.4 0-.7.2-.8.5-.1.3.1.6.4.8v.6c0 .2.2.4.4.4s.4-.2.4-.4v-.6c.3-.2.5-.5.4-.8-.1-.3-.4-.5-.8-.5Z" />
    </g>
  ),
  // Official OpenCode logo (verbatim 240x300 geometry scaled into the 24x24
  // icon grid with centered 4:5 aspect ratio).
  opencode: (
    <g stroke="none" transform="translate(3.6 1.5) scale(0.07)">
      <path d="M180 240H60V120H180V240Z" fill="#EEEEEE" fillOpacity="0.28" />
      <path d="M180 60H60V240H180V60ZM240 300H0V0H240V300Z" fill="#EEEEEE" />
    </g>
  ),
  // Official OpenRouter logo (verbatim 24x24 geometry, brand lime).
  openrouter: (
    <g fill="#C8FF00" stroke="none">
      <path d="M18.654 3.87a5.087 5.087 0 110 10.174L23.7 19.09c.64.641.187 1.737-.72 1.737H8.48a8.479 8.479 0 010-16.958h10.175zM8.479 7.26a5.087 5.087 0 100 10.176 5.087 5.087 0 000-10.175z" />
    </g>
  ),
  power: (
    <>
      <path d="M12 3v9" />
      <path d="M6.3 6.3a8 8 0 1 0 11.4 0" />
    </>
  ),
  radiance: (
    <g fill="#EF4444" stroke="none">
      <path d="M7 2H22V17L17 12V7H12Z" />
      <path d="M2 7V22H17L12 17H7V12Z" />
      <path d="M12 8.5L15.5 12L12 15.5L8.5 12Z" />
    </g>
  ),
  refresh: (
    <>
      <path d="M21 12a9 9 0 1 1-2.64-6.36" />
      <path d="M21 3v6h-6" />
    </>
  ),
  settings: (
    <>
      <path d="M4 6h10" />
      <path d="M18 6h2" />
      <circle cx="16" cy="6" r="2" />
      <path d="M4 12h2" />
      <path d="M10 12h10" />
      <circle cx="8" cy="12" r="2" />
      <path d="M4 18h10" />
      <path d="M18 18h2" />
      <circle cx="16" cy="18" r="2" />
    </>
  ),
  shield: (
    <>
      <path d="M12 3 5 6v5c0 4.4 3 8.4 7 10 4-1.6 7-5.6 7-10V6l-7-3Z" />
      <path d="m9 12 2 2 4-4" />
    </>
  ),
  sparkles: (
    <>
      <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" />
      <path d="M5 17l.6 1.5L7 19l-1.4.5L5 21l-.6-1.5L3 19l1.4-.5L5 17z" />
      <path d="M19 3l.5 1.2L20.7 4.7l-1.2.5L19 6.4l-.5-1.2-1.2-.5 1.2-.5L19 3z" />
    </>
  ),
  // Official Strata mark extracted from app/host/public/brand/strata-lockup-dark.svg.
  // Wordmark paths are omitted; the viewBox is cropped to the three rounded
  // bars' bounding box so the mark fills the icon tile.
  strata: (
    <svg viewBox="5 5 38 38" width="24" height="24" stroke="none">
      <rect x="11" y="9" width="26" height="7" rx="3.5" fill="#EEF1F3" />
      <rect x="5" y="20.5" width="38" height="7" rx="3.5" fill="#34D399" />
      <rect x="11" y="32" width="26" height="7" rx="3.5" fill="#EEF1F3" />
    </svg>
  ),
  terminal: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="m7 9 3 3-3 3" />
      <path d="M13 15h4" />
    </>
  ),
  trash: (
    <>
      <path d="M4 7h16" />
      <path d="M10 11v6" />
      <path d="M14 11v6" />
      <path d="M6 7l1 13a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-13" />
      <path d="M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2" />
    </>
  ),
  wallet: (
    <>
      <path d="M3 7a2 2 0 0 1 2-2h14v4" />
      <path d="M3 7v10a2 2 0 0 0 2 2h16V9H5a2 2 0 0 1-2-2Z" />
      <path d="M16 13h.01" />
    </>
  ),
  x: (
    <>
      <path d="M18 6 6 18" />
      <path d="m6 6 12 12" />
    </>
  ),
  zap: <path d="M13 2 3 14h7l-1 8 10-12h-7l1-8Z" />,
};

interface IconProps extends SVGProps<SVGSVGElement> {
  name: IconName;
}

export function Icon({ name, className = "h-4 w-4", ...props }: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
      {...props}
    >
      {paths[name]}
    </svg>
  );
}
