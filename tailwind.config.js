/** @type {import('tailwindcss').Config} */
const token = (name) => `rgb(var(--c-${name}) / <alpha-value>)`;

export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        bg: token("bg"),
        surface: token("surface"),
        subtle: token("subtle"),
        line: token("line"),
        ink: token("ink"),
        muted: token("muted"),
        accent: token("accent"),
        "accent-fg": token("accent-fg"),
        "accent-soft": token("accent-soft"),
        danger: token("danger"),
        "danger-soft": token("danger-soft"),
        success: token("success"),
        warn: token("warn"),
        "warn-soft": token("warn-soft"),
      },
      fontFamily: {
        sans: [
          '"Segoe UI Variable"', '"Segoe UI"', '"Yu Gothic UI"', '"Hiragino Sans"',
          '"Noto Sans JP"', "system-ui", "sans-serif",
        ],
      },
      boxShadow: {
        card: "0 1px 2px rgb(0 0 0 / 0.04), 0 8px 24px rgb(0 0 0 / 0.06)",
        pop: "0 12px 40px rgb(0 0 0 / 0.18)",
      },
    },
  },
  plugins: [],
};
